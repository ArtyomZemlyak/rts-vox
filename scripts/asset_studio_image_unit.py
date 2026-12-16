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


def dimensions(boxes, max_edge=128):
    if type(max_edge) is not int or not 12 <= max_edge <= 128:
        raise ValueError("max_edge must be an integer from 12 to 128")
    # Solve the three aspect ratios in log space with equal view weights.
    ratios = {k: (b-a)/(d-c) for k, (a, c, b, d) in boxes.items()}
    xy, xz, zy = (ratios[k] for k in ("side", "top", "front"))
    error = xy / (xz * zy)
    section = ratios["section"] / xy
    if not 0.6 <= error <= 1.67 or not 0.8 <= section <= 1.25:
        raise ValueError("inconsistent aspect ratios across AI views")
    ratio = (xy / error**(1/3), 1, zy * error**(1/3))
    for longest in range(max_edge, 7, -1):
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


def crop_ground_line(mask, box, edge):
    """Exclude a drawing baseline only when it extends beyond BOTH feet."""
    x0,y0,x1,y1 = box
    w = x1-x0
    y = y1
    # JPEG antialiasing can leave a partial row below the baseline.
    if sum(mask[(y-1)*edge+x0:(y-1)*edge+x1])*10 < 9*w:
        y -= 1
    end = y
    while y>y0 and sum(mask[(y-1)*edge+x0:(y-1)*edge+x1])*10 >= 9*w:
        y -= 1
    if not 0 < end-y <= max(2,(y1-y0)//100) or y==y0:
        return box
    rows = mask[(y-1)*edge+x0:(y-1)*edge+x1]
    if sum(rows)*4>3*w or sum(rows)<2 or not (rows[:w//2].count(1) and rows[w//2:].count(1)):
        return box
    cols = [i for i in range(x0,x1) if sum(mask[y0*edge+i:y*edge+i:edge])>=2]
    line = mask[y*edge+x0:y*edge+x1]
    if (not cols or rows.find(b"\1")-line.find(b"\1") < max(2,w//40)
            or line.rfind(b"\1")-rows.rfind(b"\1") < max(2,w//40)) :
        return box
    return cols[0],y0,cols[-1]+1,y


def read_sheet(path, read_rgb, *, register=None, max_edge=128):
    pixels = read_rgb(path, EDGE, EDGE)
    mask = bytes(int(not (r > 140 and b > 130 and min(r,b)-g > 85)) for r,g,b in pixels)
    boxes = bounds(mask, EDGE)
    for name in ("front", "side", "section"):
        boxes[name] = crop_ground_line(mask, boxes[name], EDGE)
    nx, ny, nz = size = register or dimensions(boxes,max_edge)
    masks, colors = {}, {}
    for key, w, h in (("front", nz, ny), ("side", nx, ny), ("top", nx, nz), ("section", nx, ny)):
        # With +X at screen right on the side, the camera facing the nose sees -Z to its right.
        masks[key], colors[key] = sample(pixels, mask, boxes[key], w, h, flip=key == "front")
        if sum(masks[key]) < w*h//10:
            raise ValueError(f"{key} view is too sparse")
    return size, masks, colors, boxes


def _outline_overlap(top, footprint, width, height):
    """Ignore fully enclosed key-colour holes for registration only."""
    from collections import deque
    def filled(mask):
        result = bytearray(mask)
        queue = deque(i for i,v in enumerate(mask) if not v and (
            i//width in (0,height-1) or i%width in (0,width-1)))
        while queue:
            i = queue.popleft()
            if result[i]:
                continue
            result[i]=2
            for j in (i-width,i+width,i-1,i+1):
                if (0 <= j < len(mask) and not result[j]
                        and (i//width==j//width or i%width==j%width)):
                    queue.append(j)
        return bytes(x != 2 for x in result)
    a,b=filled(top),filled(footprint)
    shared=sum(x & y for x,y in zip(a,b))
    return shared / max(1,sum(a)+sum(b)-shared)


def read_layers(path, read_rgb, size, top, *, air=None):
    """Four top plans, in reading order from lowest to highest. Black means air."""
    nx, _, nz = size
    pixels = read_rgb(path, EDGE, EDGE)
    foreground = bytes(not (r > 140 and b > 130 and min(r,b)-g > 85) for r,g,b in pixels)
    views = bounds(foreground, EDGE)
    # Leave room for near-black compression noise without losing finish 4 (23,23,26).
    material = bytes(hit and max(rgb) > 16 for hit,rgb in zip(foreground,pixels))
    if air is not None:
        black = bytes(max(rgb) <= 12 for rgb in pixels)
    match = paint.matcher(PALETTE)
    layers, stats = [], []
    for key in ("top", "side", "front", "section"):
        box = views[key]
        x0,y0,x1,y1 = box
        ratio = (x1-x0)*nz / ((y1-y0)*nx)
        if not 0.75 <= ratio <= 4/3:
            raise ValueError(f"layer {len(layers)+1} aspect ratio mismatch ({ratio:.2f})")
        footprint, _ = sample(pixels, foreground, box, nx, nz)
        common = sum(a & b for a,b in zip(top,footprint))
        iou = common / (sum(top)+sum(footprint)-common)
        # Small nonuniform stretches are acceptable only if resampling
        # reproduces the roof outline with higher confidence. Missing colour
        # inside an enclosed contour never becomes evidence for a void.
        minimum = 0.90 if 0.80 <= ratio <= 1.25 else 0.93
        if iou < minimum and (iou < 0.82 or _outline_overlap(top, footprint, nx, nz) < minimum):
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
        if air is not None:
            # Missing foreground (magenta), navy paint and antialiasing are
            # different from explicit, nearly pure black across a whole cell.
            _, samples = sample(pixels, black, box, nx, nz)
            # Two scanlines per voxel, each spans the full width of the plan.
            def solid_black(j):
                z, x = divmod(j, nx)
                row = (2*z*nx+x)*6
                return all(255 not in samples[p:p+6] for p in (row, row+6*nx))
            air.append(bytes(int(a and b and not c and solid_black(j))
                             for j,(a,b,c) in enumerate(zip(top,footprint,mask))))
        layers.append(layer)
        stats.append(dict(iou=round(iou,4),fill=round(fill,4)))
    if air is not None and len(set(layers)) != 4:
        raise ValueError("void plans must be four distinct layers")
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


def carve_plans(size, volume, air, skin, *, cuts=""):
    """Use only measured empty interior samples. Never refill existing air."""
    if __package__:
        from . import asset_studio_image_sections as sections
    else:
        import asset_studio_image_sections as sections

    nx, ny, nz = size
    if len(air) != 4 or any(len(m) != nx*nz for m in air):
        raise ValueError("expected four registered air plans")
    # A ramp beneath a bridge can border sealed air. The exterior skin
    # then covers neither the shaped cell itself nor its backing.
    protected = bytearray(skin)
    raster.protect_shapes(size, volume, cuts, protected)
    # Keep one-pixel contour lines, seams and isolated speckle solid. A cut
    # requires evidence on both horizontal axes, never an inferred dark colour.
    supported = []
    for plane in air:
        mask = bytearray(nx*nz)
        for z in range(1, nz-1):
            for j in range(z*nx+1, z*nx+nx-1):
                mask[j] = plane[j] and (plane[j-1]+plane[j+1]+plane[j-nx]+plane[j+nx] >= 3)
        supported.append(mask)
    filled = bytearray(map(bool, volume))
    carved = bytearray(len(volume))
    by_plane = [0]*4
    for i, cell in enumerate(volume):
        if (cell & 15) != raster.ARMOUR or protected[i]:
            continue
        z, r = divmod(i, nx*ny)
        y, x = divmod(r, nx)
        j = x + z*nx
        # The longitudinal cut already supplied a measurement here. Only
        # carve if the horizontal sample is closer, never through that plane.
        k = (4*y+2)//ny
        distance = abs(4*(2*y+1) - (2*k+1)*ny)
        if supported[k][j] and distance < 4*abs(2*z+1-nz):
            filled[i] = 0
            carved[i] = 1
            by_plane[k] += 1
    restored, count = sections._restore_connectivity(nx, ny, nz, filled, carved)
    if count != 1:
        raise ValueError("interior cuts disconnected the model")
    result = bytes(cell if filled[i] else 0 for i,cell in enumerate(volume))
    removed = sum(carved)
    if not removed:
        raise ValueError("no enclosed voids supported by plans, retry without --voids")
    return result, dict(candidates=by_plane, restored=restored, removed=removed,
                        components=count, mask_sha256=hashlib.sha256(carved).hexdigest())




def registered_air(path, read_rgb, size, volume, split, mirror=True):
    """Align AI plans to *occupied* pixels, preserving the original pivot."""
    if __package__:
        from . import asset_studio_image_sections as sections
    else:
        import asset_studio_image_sections as sections
    w, h, d = size
    top = bytes(any(volume[x+w*(y+h*z)] for y in range(h)) for z in range(d) for x in range(w))
    xs = [i%w for i,v in enumerate(top) if v]
    zs = [i//w for i,v in enumerate(top) if v]
    x0,z0 = min(xs),min(zs)
    ww,dd = max(xs)-x0+1,max(zs)-z0+1
    cropped = bytes(top[x+x0+w*(z+z0)] for z in range(dd) for x in range(ww))
    air = []
    _, stats = read_layers(path, read_rgb, (ww,h,dd), cropped, air=air)
    def registered(a,x,z):
        if not (x0<=x<x0+ww and z0<=z<z0+dd):
            return 0
        return a[x-x0+ww*(z-z0)]
    planes = [bytes(registered(a,x,z) and (not mirror or registered(a,x,d-1-z))
                    for z in range(d) for x in range(w)) for a in air]
    occ = bytes(map(bool,volume))
    skin = sections._exterior_shell_mask(*size, occ, sections._exterior_air_mask(*size,occ))
    # Both sides of the joint become exterior as soon as the head rotates.
    for i in range(len(volume)):
        if i//w%h in (split-1,split):
            skin[i] = 1
    result, report = carve_plans(size, volume, planes, skin)
    for lower,upper in [(0,split),(split,h)]:
        half = bytes(v if lower<=i//w%h<upper else 0 for i,v in enumerate(result))
        if any(half) and len(sections._label_components(*size,half)[1])!=1:
            raise ValueError("cuts separate a moving section")
    report.update(planes=stats)
    return bytes(a!=b for a,b in zip(result,volume)),report



def image_suffix(path):
    # Some image services name JPEG attachments ".png". Keep their bytes,
    # then use the regular JPEG freeze step for portable recipe playback.
    with path.open("rb") as stream:
        header = stream.read(8)
    if header.startswith(b"\xff\xd8\xff"):
        return ".jpg"
    if header == b"\x89PNG\r\n\x1a\n":
        return ".png"
    return path.suffix.lower()


def companion(sheet, suffix):
    for extension in (".png", ".jpg", ".jpeg"):
        path = sheet.with_name(sheet.stem + suffix + extension)
        if path.is_file():
            return path
    return None


def resolve_inputs(sheet, profile="auto", depth=None, layers=None, voids=None, require_complete=False):
    """Discover siblings only on initial import. A recipe never depends on discovery."""
    auto = profile == "auto"
    if auto:
        profile = "studio"
        depth = depth or companion(sheet, "-depth")
        if layers is None and voids is None:
            layers = voids = companion(sheet, "-cuts")
    missing = [name for name, value in (("depth", depth), ("layers", layers), ("voids", voids)) if not value]
    if require_complete and (profile != "studio" or missing):
        raise ValueError("complete import requires studio profile, missing passes: " + ", ".join(missing))
    if auto and missing:
        print("Review: preview only, missing passes: " + ", ".join(missing))
    return profile, depth, layers, voids


def recipe(path, read_rgb, depth=None, profile="hybrid", layers=None, voids=None, width=None, fit_contours=False, max_edge=128):
    size, *_ = read_sheet(path, read_rgb, max_edge=max_edge)
    spec = {"ai_sheet": path.name, "ai_profile": profile}
    if max_edge!=128:
        spec["ai_max_edge"] = max_edge
    if fit_contours:
        spec["ai_contour_fit"] = True
    if width:
        spec["ai_width"] = width.name
    if depth:
        spec["ai_depth"] = depth.name
    if layers is not None:
        spec["ai_layers"] = layers.name
    if voids is not None:
        spec["ai_voids"] = voids.name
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


def depth_registration(boxes, depth_boxes):
    """Check original boxes before resampling can hide a stretched camera."""
    def aspect(box):
        x0,y0,x1,y1 = box
        return (x1-x0)/(y1-y0)
    ratios = {}
    for key in VIEWS:
        ratio = aspect(depth_boxes[key])/aspect(boxes[key])
        if not 1/1.10 <= ratio <= 1.10:
            raise ValueError(f"{key} depth aspect ratio mismatch before resampling ({ratio:.3f})")
        ratios[key] = round(ratio,4)
    return ratios


def constrain_width(size, shell, side_mask, registered, colors):
    """Constrain ambiguous lateral extrusions from a centered width atlas.

    Grey is the fraction of total vehicle width at a side pixel. The widest
    region at an elevation is the witness for the front projection. Never
    trim it, a disjoint side ray, or the sole witness for a roof pixel.
    """
    if __package__:
        from . import asset_studio_image_sections as sections
    else:
        import asset_studio_image_sections as sections
    nx, ny, nz = size
    common = sum(a & b for a,b in zip(side_mask, registered))
    iou = common / max(1, sum(side_mask)+sum(registered)-common)
    if iou < 0.94:
        raise ValueError(f"width silhouette mismatch ({iou:.2%})")
    widths = {}
    for j, valid in enumerate(side_mask):
        if not (valid and registered[j]):
            continue
        row, x = divmod(j, nx)
        start = (2*row*nx+x)*6
        pixels = [colors[p:p+3] for p in (start, start+3, start+6*nx, start+6*nx+3)]
        gray = sorted(sum(p)//3 for p in pixels if tuple(p)!=KEY and max(p)-min(p)<24)
        if gray:
            widths[(ny-1-row)*nx+x] = gray[len(gray)//2]
    if len(widths)<0.90*common or not widths or max(widths.values())-min(widths.values())<90:
        raise ValueError("width sheet needs registered, contrasting grayscale data")
    # A one-pixel registration gap on a fin otherwise creates a full
    # lateral wall. Only interpolate within the original side contour,
    # from independently supported narrow widths on two axes. Do not
    # propagate interpolated values into any further samples.
    inferred = {}
    for j, valid in enumerate(side_mask):
        row, x = divmod(j, nx)
        i = (ny-1-row)*nx+x
        if not valid or i in widths:
            continue
        across = [widths[k] for k in (i-1,i+1) if k in widths and k//nx==i//nx]
        vertical = [widths[k] for k in (i-nx,i+nx) if k in widths]
        if across and vertical and max(across+vertical)<80:
            inferred[i] = max(across+vertical)
    widths.update(inferred)
    body = bytearray(shell)
    carved = bytearray(len(body))
    counts = [0]*(nx*nz)
    for i, cell in enumerate(shell):
        if cell:
            counts[i%nx+nx*(i//(nx*ny))] += 1
    stride = nx*ny
    for y in range(ny):
        base = y*nx
        row = [widths.get(base+x,0) for x in range(nx)]
        widest = max(row)
        for x, level in enumerate(row):
            i = base+x
            if i not in widths or level+24 >= widest or level >= 128:
                continue
            ray = [z for z in range(nz) if shell[i+z*stride]]
            if not ray:
                continue
            # Isolated samples at a depth discontinuity must not force the
            # entire central span to stay solid. Preserve separate structures
            # with substantial spans and never remove the last roof witness.
            spurs = []
            if ray[-1]-ray[0]+1!=len(ray):
                if nz//2 not in ray:
                    continue
                a = b = nz//2
                while a-1 in ray:
                    a -= 1
                while b+1 in ray:
                    b += 1
                spurs = [z for z in ray if not a<=z<=b]
                # A shallow stair at the edge of a different projection
                # can leave two detached strips beside a much narrower
                # centre. Require the registered sheet to confirm a thin
                # span on both axes before discarding such strips.
                if len(spurs)>2 or len(spurs)*5>len(ray):
                    vertical = min(widths.get(k,255) for k in (i-nx,i+nx))
                    across = min((widths.get(base+other,255) for other in (x-1,x+1)
                                  if 0<=other<nx), default=255)
                    if max(level,vertical,across)>=80 or 2*len(spurs)>len(ray):
                        continue
                ray = list(range(a,b+1))
            # A centered thickness signal cannot locate an off-centre part.
            if abs(ray[0]+ray[-1]+1-nz)>max(2,nz//12):
                continue
            target = max(3,round(nz*level/255))
            if level < 64:
                # The narrow top of an isolated spike can be thinner than
                # the grey level quantisation. Bound by its visible span.
                left = right = x
                while left and side_mask[(ny-1-y)*nx+left-1]:
                    left -= 1
                while right+1<nx and side_mask[(ny-1-y)*nx+right+1]:
                    right += 1
                target = min(target,max(3,right-left+1))
            # Measure the entire ray before discarding isolated ends.
            # Do not clip below the target or pick a side on a tied pair.
            extra = len(ray)+len(spurs)-target
            for z in sorted(spurs, key=lambda z: -abs(2*z+1-nz)):
                if extra <= 0:
                    break
                mirror = nz-1-z
                pair = mirror in spurs and mirror != z
                if pair and z > mirror:
                    continue
                ends = (z,mirror) if pair else (z,)
                if len(ends)>extra or any(counts[x+nx*p]<2 for p in ends):
                    continue
                for p in ends:
                    extra -= 1
                    counts[x+nx*p] -= 1
                    body[i+stride*p] = 0
                    carved[i+stride*p] = 1
            for k in range(max(0,(len(ray)-target)//2)):
                ends = (ray[k],ray[-1-k])
                if any(counts[x+nx*z]<2 for z in ends):
                    break
                for z in ends:
                    counts[x+nx*z] -= 1
                    body[i+stride*z] = 0
                    carved[i+stride*z] = 1
    # Retain complete original spans where the measured thickness would
    # erase a front pixel. This also keeps disjoint support rails intact.
    for y in range(ny):
        for z in range(nz):
            j = (z*ny+y)*nx
            if any(shell[j:j+nx]) and not any(body[j:j+nx]):
                for i in range(y*nx,(y+1)*nx):
                    if carved[i+z*stride]:
                        for a in range(i,len(body),stride):
                            body[a] = shell[a]
                            carved[a] = 0
    restored, components = sections._restore_connectivity(nx,ny,nz,body,carved)
    if components != 1:
        raise ValueError("width sheet disconnected the body")
    return bytes(body), dict(removed=sum(carved), restored=restored, side_iou=iou, interpolated=len(inferred))


def slope_runs(size, volume, shapes, sources):
    """Match actual one-rise-per-cell edges, including open roofs below bridges."""
    nx,ny,nz = size
    plane = nx*ny
    for i,c in enumerate(volume):
        if c&15 != raster.ARMOUR:
            continue
        z,r = divmod(i,plane)
        y,x = divmod(r,nx)
        if not 0 < y < ny-1 or not volume[i-nx] or volume[i+nx]:
            continue
        options = []
        for u,w,step,code in ((x,nx,1,2),(z,nz,plane,4)):
            if not 0<u<w-1:
                continue
            for sign in (-1,1):
                up,down=i+sign*step,i-sign*step
                if volume[down] or not volume[down-nx]:
                    continue
                if not volume[up] or not volume[up+nx] or (y+2 < ny and volume[up+2*nx]):
                    continue
                options.append(code+int(sign<0))
        if len(options)==1 and i not in shapes:
            shapes[i]=options[0]
            sources["run"]+=1


def roof_shapes(size, volume, colors, depth, *, runs=False):
    """Select a finite block shape from measured silhouettes and depth.

    Only exposed top cells with full backing are eligible. A ramp falls toward
    an adjacent lower column. No displacement or colour-dependent fitting.
    """
    nx,ny,nz = size
    def samples(raw, w, u, v):
        origin = 6*(v*2*w+u)
        for di in (0,3,w*6,w*6+3):
            yield tuple(raw[origin+di:origin+di+3])
    heights = [-1]*(nx*nz)
    levels = [-1]*(nx*nz)
    for i, cell in enumerate(volume):
        if cell:
            z,r = divmod(i,nx*ny)
            y,x = divmod(r,nx)
            heights[x+nx*z] = y
    if depth is not None:
        for i in range(len(heights)):
            values = [sum(rgb)//3 for rgb in samples(depth["top"],nx,i%nx,i//nx) if rgb!=KEY]
            if values:
                levels[i] = sum(values)//len(values)
    shapes = {}
    sources = {"silhouette":0, "depth":0}
    for j,y in enumerate(heights):
        if y<=0:
            continue
        z,x = divmod(j,nx)
        i = x+nx*(y+ny*z)
        if volume[i]&15 != raster.ARMOUR or not volume[i-nx]:
            continue
        # A visible edge seen by the side or front camera carries two
        # sub-samples along that axis. Missing upper half means a slab.
        votes = []
        for view,w,u,step,inc in (("side",nx,x,1,2),("front",nz,z,nx,4)):
            quad = list(samples(colors[view], w, u, ny-1-y))
            cover = [p!=KEY for p in quad]
            if cover==[False,False,True,True]:
                votes.append(1)
            elif cover==[False,True,True,True] and u and heights[j-step]==y-1:
                votes.append(inc)
            elif cover==[True,False,True,True] and u+1<w and heights[j+step]==y-1:
                votes.append(inc+1)
        if votes and len(set(votes))==1:
            shapes[i]=votes[0]
            sources["silhouette"]+=1
            continue
        if levels[j]<0 or votes:
            continue
        # Use the dominant measured gradient across a one-cell stair. Require
        # a higher or equal shoulder opposite the edge, so rails stay square.
        choices=[]
        for u,w,step,inc in ((x,nx,1,2),(z,nz,nx,4)):
            if not 0<u<w-1:
                continue
            for sign in (-1,1):
                low,high = j+sign*step,j-sign*step
                if heights[low]!=y-1 or heights[high]<y or min(levels[low],levels[high])<0:
                    continue
                gradient = levels[high]-levels[low]
                if gradient>=12 and levels[low]-4<=levels[j]<=levels[high]+4:
                    choices.append((gradient,inc+int(sign>0)))
        choices.sort(reverse=True)
        if choices and (len(choices)==1 or choices[0][0]-choices[1][0]>=8):
            shapes[i]=choices[0][1]
            sources["depth"]+=1
    if runs:
        sources["run"] = 0
        slope_runs(size, volume, shapes, sources)
    packed = "".join(f"{i:05x}{shapes[i]}" for i in sorted(shapes))
    slabs=sum(code==1 for code in shapes.values())
    return packed, dict(slabs=slabs, wedges=len(shapes)-slabs, source=sources,
                        sha256=hashlib.sha256(packed.encode("ascii")).hexdigest())




def compile_body(path, read_rgb, size, core_size, mobile, micro, comparisons, metrics, depth=None, profile="classic", *, layers=None, voids=None, width=None, fit_contours=False, max_edge=128, projection=None, range_sheet=None, section_depth=None, mobility=None, concept=None, camera=None):
    if __package__:
        from .asset_studio_image_relief import relief
        from . import asset_studio_visual_hull as hull
        from . import asset_studio_image_sections as sections
    else:
        from asset_studio_image_relief import relief
        import asset_studio_visual_hull as hull
        import asset_studio_image_sections as sections

    if profile not in ("classic", "hybrid", "studio"):
        raise ValueError("ai_profile must be classic, hybrid or studio")
    if type(fit_contours) is not bool or (fit_contours and profile != "studio"):
        raise ValueError("ai_contour_fit needs studio profile and a boolean")
    hybrid = profile != "classic"
    if voids is not None and not hybrid:
        raise ValueError("ai_voids requires the hybrid or studio profile")
    if layers is not None and not hybrid:
        raise ValueError("ai_layers requires the hybrid or studio profile")
    measured, masks, colors, boxes = read_sheet(path, read_rgb, max_edge=max_edge)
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
    depth_stats = dc = None
    if depth is not None:
        _, dm, dc, db = read_sheet(depth, read_rgb, register=size)
        ratios = depth_registration(boxes, db) if hybrid else None
        shell, depth_stats = relief(size, shell, masks, dm, dc, coherent=hybrid)
        if hybrid:
            depth_stats["source_aspect_ratio"] = ratios
    if width is not None:
        if profile != "studio":
            raise ValueError("ai_width requires studio profile")
        _, wm, wc, wb = read_sheet(width, read_rgb, register=size)
        ratios = depth_registration(boxes, wb)
        shell, width_stats = constrain_width(size, shell, masks["side"], wm["side"], wc["side"])
        width_stats["source_aspect_ratio"] = ratios
    if projection is not None:
        if profile != "studio" or depth is None:
            raise ValueError("projection fit requires studio profile and depth")
        if __package__:
            from . import asset_studio_projection as projector
        else:
            import asset_studio_projection as projector
        levels = None
        registration = {}
        if projection != "facets":
            if range_sheet is None:
                raise ValueError("projection fit needs a registered range atlas")
            _, rm, rc, rb = read_sheet(range_sheet, read_rgb, register=size)
            depth_registration(boxes, rb)
            levels, registration = projector.read_maps(size, masks, rm, rc)
            ax,ay,bx,by=boxes["section"]
            cx,cy,dx,dy=rb["section"]
            ratio=(dx-cx)*(by-ay)/((dy-cy)*(bx-ax))
            registration["section"]["aspect"]=round(ratio,4)
            if not 1/1.1<=ratio<=1.1:
                registration["section"]["accepted"]=False
            if section_depth is not None and registration["section"]["accepted"]:
                section_depth.extend(levels["section"])
        guide = None
        if projection == "oblique":
            if not concept:
                raise ValueError("missing concept for oblique projection")
            guide = projector.oblique(size, shell, read_rgb(concept, EDGE, EDGE), EDGE, camera)
        shell, projection_stats = projector.fit(size, shell, levels, projection, mobile, mobility, guide)
        projection_stats["registration"] = registration
    # The rear trailer moves independently. Reserve the functional seats
    # on the fixed half while the original measured structure is available.
    reserved = protected = None
    if mobility == "Joint":
        reserved, fuel = raster.front_roles(size, shell, core_size)
        protected = bytes((c & 15) > raster.ARMOUR for c in reserved)
    body, cuts = sections.carve(size, shell, masks["section"], protected=protected)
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
    if fit_contours:
        # External surfaces occluded from all three cameras (e.g. the
        # inside of a loop) must not display the cutaway's interior stripes.
        outer = sections._exterior_shell_mask(*size, body, sections._exterior_air_mask(*size, body))
        for x,y,z in solid:
            if outer[x+nx*(y+ny*z)]:
                # The corresponding elevation preserves detail across the
                # thickness of a lintel. Fall back to the side at its rim.
                f = front[(ny-1-y)*nz+z]
                s = side[(ny-1-y)*nx+x]
                along_x = (x-1,y,z) not in solid or (x+1,y,z) not in solid
                along_z = (x,y,z-1) not in solid or (x,y,z+1) not in solid
                # Emissive material in the side projection must wrap its
                # narrow features instead of inheriting a distant plate.
                wrap = along_x and not along_z and s not in (5, 7, 9, 12)
                finishes[x,y,z] = (f if wrap else s) or finishes[x,y,z]
    for cell, (_, _, i, u, v) in raster.surface_map(solid, ny, 5).items():
        panel, stride = planes[i % 3]
        finishes[cell] = panel[v*stride+u] or finishes[cell]
    if reserved is None:
        volume, fuel = raster.encode_body(size, solid, finishes, core_size, mobile)
    else:
        marked = bytearray(len(body))
        for x, y, z in solid:
            i = x + nx * (y + ny * z)
            marked[i] = (finishes[x, y, z] << 4) | (reserved[i] & 15)
        volume = bytes(marked)
    stock = bytes(((c & 15)-1)*16 + (c >> 4) if c else 0 for c in volume)
    tiles, detail = paint.bake(size, stock, colors, PALETTE)
    if hybrid:
        volume, encoded = fit_tiles(tiles, volume, size)
    else:
        encoded = ron_tiles(tiles, volume, size)
    # Measure roof geometry before either interior pass. Keep the solid
    # backing of every selected shape, even when called without a report.
    if profile == "studio":
        packed, shape_stats = roof_shapes(size, volume, source_colors, dc, runs=fit_contours)
    if layers is not None or voids is not None:
        exterior = sections._exterior_air_mask(*size, body)
        skin = sections._exterior_shell_mask(*size, body, exterior)
    if voids is not None:
        air = []
        plans, layer_stats = read_layers(voids, read_rgb, size, masks["top"], air=air)
        volume, void_stats = carve_plans(size, volume, air, skin,
                                         cuts=packed if profile == "studio" else "")
        void_stats["planes"] = layer_stats
        # Preserve *all six* first hits and all painted faces, not just
        # a count of the silhouette pixels from the three reference views.
        if any(skin[i] and not v for i,v in enumerate(volume)):
            raise ValueError("voids changed an exterior cell")
        solid = {(x,y,z) for x,y,z in solid if volume[x+nx*(y+ny*z)]}
    if layers is not None:
        if layers != voids:
            plans, layer_stats = read_layers(layers, read_rgb, size, masks["top"])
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
        if projection is not None:
            metrics["image_unit"]["projection"] = projection_stats
        if profile == "studio":
            metrics["cuts"], metrics["image_unit"]["shapes"] = packed, shape_stats
        if width is not None:
            metrics["image_unit"]["width"] = width_stats
        if voids is not None:
            metrics["image_unit"]["voids"] = void_stats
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
