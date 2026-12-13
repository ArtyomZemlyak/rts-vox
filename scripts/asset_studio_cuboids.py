"""Preserve an authored cuboid body's occupancy and roles when adding surface art."""
from collections import Counter, defaultdict
from itertools import product

try:
    import asset_studio_grid as grid
    import asset_studio_raster as raster
except ModuleNotFoundError:
    from scripts import asset_studio_grid as grid
    from scripts import asset_studio_raster as raster

ROLES = ("Armour", "Core", "Engine", "Weapon", "Sensor")
FINISHES = ("Plate", "Gun", "Optic", "Rubber", "Core", "Steel", "Energy", "Ivory")
DEFAULT = (0, 1, 5, 4, 2, 3)


def part_cells(part):
    """Clip the prism at signed edges before resolving overlaps or painting.

    A +y-x cut removes a staircase at the top/left edge, extruded along z.
    Depth is measured inward from the first face, run along the second.
    """
    lo, hi = part["min"], part["max"]
    cuts = part.get("cuts", [])
    if not isinstance(cuts, list) or len(cuts) > 12:
        raise ValueError("cuts must be a list of up to twelve distinct edges")
    planes, seen = [], set()
    for cut in cuts:
        if (not isinstance(cut, dict) or set(cut) - {"edge", "depth", "run"}
                or not {"edge", "depth"} <= cut.keys()):
            raise ValueError("a cut requires edge, depth and optional run")
        edge = cut["edge"]
        if (not isinstance(edge, str) or len(edge) != 4 or edge[0] not in "+-"
                or edge[2] not in "+-" or edge[1] not in "xyz" or edge[3] not in "xyz"
                or edge[1] == edge[3]):
            raise ValueError("expected two signed faces on distinct axes, e.g. +y-x")
        key = frozenset((edge[:2], edge[2:]))
        if key in seen:
            raise ValueError("duplicate cut edge")
        seen.add(key)
        a, b = "xyz".index(edge[1]), "xyz".index(edge[3])
        depth, run = cut["depth"], cut.get("run", 1)
        if (type(run) is not int or not 1 <= run <= 4 or type(depth) is not int
                or not 1 <= depth < hi[a] - lo[a] or depth*run >= hi[b] - lo[b]):
            raise ValueError("cut must fit both spans and have a run of 1..4 cells")
        # Signed distance in integer cells. Both incident faces retain a landing.
        da, db = (1 if edge[0] == "-" else -1), (1 if edge[2] == "-" else -1)
        oa, ob = lo[a] if da == 1 else hi[a]-1, lo[b] if db == 1 else hi[b]-1
        planes.append((a, b, run*da, db, run*(depth+da*oa) + db*ob))
    cells = product(*(range(a, b) for a, b in zip(lo, hi)))
    if not planes:
        yield from cells
        return
    kept = False
    for p in cells:
        if all(p[a]*ka + p[b]*kb >= bound for a, b, ka, kb, bound in planes):
            kept = True
            yield p
    if not kept:
        raise ValueError("cuts removed the entire part")


def volume_of(parts):
    """Match the client's ordered cuboid writes, including inherited finishes."""
    body = {}
    for part in parts:
        role = ROLES.index(part["role"])+1
        finish = FINISHES.index(part["finish"])+1 if "finish" in part else 0
        for xyz in part_cells(part):
            code = finish or body.get(xyz, 0) >> 4
            body[xyz] = code << 4 | role
    return body


def project(body, size):
    """Use actual first intersections, including open passages and undercuts."""
    nx, ny, nz = size
    depth = [[[-1]*w for _ in range(h)] for _, _, _, _, w, h in grid.frames(size)]
    views = [[[0]*w for _ in range(h)] for _, _, _, _, w, h in grid.frames(size)]
    owners = [{} for _ in depth]
    for (x, y, z), code in body.items():
        for i, (u, v) in enumerate(raster.project(x, y, z, ny)*2):
            d = (x, nz-1-z, y, nx-1-x, z, ny-1-y)[i]
            if d > depth[i][v][u]:
                depth[i][v][u] = d
                owners[i][u, v] = (x, y, z)
                views[i][v][u] = code >> 4 or DEFAULT[code & 15]
    return depth, views, owners


def template(body, size):
    depth, views, _ = project(body, size)
    return grid.guide(size, views, shell=depth, palette=grid.FINISH_RGB)


def paintable(raw):
    return raw & 15 == 1 and raw >> 4 not in (3, 5, 7)


def read_paint(body, size, path, read_rgb, rollers=None):
    depth, base, owners = project(body, size)
    pixels = None

    def read(*args, **kwargs):
        nonlocal pixels
        pixels = read_rgb(*args, **kwargs)
        return pixels

    front, back, tiles, scores = grid.read_atlas(
        path, size, read, base, shell=depth, classify=grid.pigment)
    views = front + raster.register_reverse(front, back)
    print(path.name, "mask IoU", *(f"{a/b:.1%}" for a, b in scores))
    samples = {}
    for i, panel in enumerate(owners):
        for (u, v), pos in panel.items():
            raw = body[pos]
            if not paintable(raw):
                continue
            main = views[i][v][u]
            codes = raster.tile_at(tiles, size, i, u, v) or (main,)*4
            samples.setdefault(pos, {})[raster.FACE[i]] = (main, codes)
    if rollers:
        align_rollers(samples, size, pixels, *rollers)
    return samples, (views, tiles, scores)


def combined_sheet(original, width, owners, side, samples):
    """Report the requested colours after isolated passes but before RON packing."""
    sheet = bytearray(original)
    for (u, v), pos in owners.items():
        tile = samples.get(pos, {}).get(side)
        if tile:
            a, b, c, d = tile[1]
            start = 2*(v*width+u)
            sheet[start:start+2] = bytes([a*16+b, c*16+d])
    return sheet


def encode(body, size, samples):
    """RON stores one base finish and up to one signed detail face per cell."""
    nx, ny, nz = size
    volume = bytearray(nx*ny*nz)
    marks = []
    for (x, y, z), raw in body.items():
        index = (z*ny+y)*nx+x
        choices = samples.get((x, y, z))
        if not choices or not paintable(raw):
            volume[index] = raw
            continue
        # Maximise the number of preserved quarter-cell samples. Prefer the
        # roof and side elevations over the underside when quality ties.
        priority = (3, 2, 5, 0, 4, 4)
        options = []
        for side, (main, tile) in choices.items():
            others = [code for k, (_, codes) in choices.items() if k != side for code in codes]
            base = max(dict.fromkeys([main]+others), key=others.count)
            options.append((others.count(base), priority[side], side, base, tile))
        _, _, side, base, codes = max(options)
        volume[index] = base << 4 | (raw & 15)
        if codes != (base,)*4:
            marks.append(f"{index:05x}{side}" + "".join(f"{n:x}" for n in codes))
    return volume, "".join(sorted(marks))


def group(parts, indices):
    """Crop the selected solids, keeping their offset in the original body."""
    if (not isinstance(indices, list) or not indices
            or any(type(i) is not int or not 0 <= i < len(parts) for i in indices)
            or len(indices) != len(set(indices))):
        raise ValueError("paint group requires distinct cuboid indices")
    cells = volume_of([parts[i] for i in sorted(indices)])
    lo = tuple(map(min, zip(*cells)))
    dims = tuple(max(axis)+1-a for axis, a in zip(zip(*cells), lo))
    return {tuple(c-a for c, a in zip(p, lo)): code for p, code in cells.items()}, dims, lo


def mirror_z(samples, length):
    """Reflect position, face normal and local quadrant order together."""
    result = {}
    for (x, y, z), faces in samples.items():
        dest = result[x, y, length-1-z] = {}
        for side, (main, tile) in faces.items():
            a, b, c, d = tile
            if side < 2:
                tile = b, a, d, c
            elif side < 4:
                tile = c, d, a, b
            else:
                side ^= 1
            dest[side] = main, tile
    return result


def apply_group(body, samples, origin, updates, occupied, owners):
    for (x, y, z), values in updates.items():
        pos = x+origin[0], y+origin[1], z+origin[2]
        if occupied.get(pos) not in owners or not paintable(body[pos]):
            continue  # another cuboid owns this cell in the assembled model
        for side, value in values.items():
            adjacent = list(pos)
            adjacent[side//2] += 1 if side%2 == 0 else -1
            if tuple(adjacent) not in body:
                samples.setdefault(pos, {})[side] = value


def align_rollers(samples, dims, pixels, count, height):
    """Pool repeated round motifs in a continuous lower band of both side views."""
    nx, ny, nz = dims
    if not 1 <= height <= ny:
        raise ValueError("roller band outside group")
    # Use a common half-cell pitch so each hub lands on the same sampling phase.
    # Preserve the input colours, including small marks lost in other copies.
    xs = [x for x in range(nx) if (x, 0, 0) in samples]
    if not xs or len(xs) < 3*count or xs != list(range(xs[0], xs[-1]+1)):
        raise ValueError("rollers need a continuous row at least three cells per copy")
    pitch = 2 * ((len(xs)+count//2)//count)
    centre = xs[0]+xs[-1]+1
    radius = min(height, pitch//2, len(xs)-(count-1)*pitch//2)
    if radius < 3:
        raise ValueError("not enough room for roller repeats")
    groups = defaultdict(list)
    votes = defaultdict(Counter)
    frames = list(grid.frames(dims))
    for z, side, panel in ((0, 5, 1), (nz-1, 4, 4)):
        edge, scale, left, top, _, _ = frames[panel]
        for i in range(count):
            cx = centre + (2*i+1-count)*pitch//2
            for u, v in product(range(cx-radius, cx+radius), range(2*height)):
                pos = (u//2, v//2, z)
                if side not in samples.get(pos, {}):
                    raise ValueError("roller band intersects hidden or protected cells")
                q = u%2 + 2*(1-v%2)
                dx, dy = abs(2*(u-cx)+1), abs(2*(v-height)+1)
                if dx*dx+dy*dy <= (2*radius)**2:
                    key = min(dx, dy), max(dx, dy)
                    groups[key].append((pos, side, q))
                    # Sample before quantisation at each original (fractional)
                    # hub centre. Half-cell phase drift otherwise erases hubs.
                    x = xs[0] + (i+0.5)*len(xs)/count + (u-cx+0.5)/2
                    if panel == 4:
                        x = nx-x
                    y = ny-(v+0.5)/2
                    for a, b in product((-0.125, 0, 0.125), repeat=2):
                        px, py = left+int(scale*(x+a)), top+int(scale*(y+b))
                        rgb = pixels[py*edge*3+px]
                        if not grid.keyed(rgb):
                            code = grid.pigment(rgb)
                            # Match shadowed steel to its nearest dark swatch.
                            # Adjacent mid-grey rings otherwise fuse on small wheels.
                            if code == raster.SLATE and sum(rgb) < 3*68:
                                code = 2
                            votes[key][code] += 1
    changes = {}
    for key, locations in groups.items():
        hits = votes[key]
        if not hits:
            raise ValueError("empty roller samples")
        code = hits.most_common(1)[0][0]
        if (hits[9]+hits[10])*5 >= sum(hits.values()):
            code = 9 if hits[9] >= hits[10] else 10
        for pos, side, q in locations:
            changes.setdefault((pos, side), list(samples[pos][side][1]))[q] = code
    for (pos, side), tile in changes.items():
        samples[pos][side] = Counter(tile).most_common(1)[0][0], tuple(tile)


def group_plans(parts, groups):
    """Use the same cropped geometry and mirror checks in both recipe passes."""
    used = set()
    for path, indices, mirror, rollers in groups:
        local, dims, offset = group(parts, indices)
        copies = [(offset, indices)]
        if mirror is not None:
            other, size, origin = group(parts, mirror)
            reflected = {(x, y, dims[2]-1-z): c for (x, y, z), c in local.items()}
            if size != dims or reflected != other:
                raise ValueError("mirror_z must match all reflected cells, roles and finishes")
            copies.append((origin, mirror))
        for _, owners in copies:
            if used.intersection(owners):
                raise ValueError("overlapping paint groups")
            used.update(owners)
        yield path, local, dims, copies, rollers


def paint_groups(parts, body, samples, groups, read_rgb):
    if not groups:
        return
    occupied = {}
    for index, part in enumerate(parts):
        for xyz in part_cells(part):
            occupied[xyz] = index
    for path, local, dims, copies, rollers in group_plans(parts, groups):
        patch, _ = read_paint(local, dims, path, read_rgb, rollers)
        for i, (origin, owners) in enumerate(copies):
            updates = mirror_z(patch, dims[2]) if i else patch
            apply_group(body, samples, origin, updates, occupied, owners)
