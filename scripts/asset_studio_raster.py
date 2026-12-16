"""Compile orthographic art and semantic floor plans to game voxel data."""

from collections import Counter
from itertools import product
from statistics import median_low


PANEL = 192
# Finish codes are the same as the authored-body RON and UnitBody.
PALETTE = (
    (4, (30, 34, 41)),
    (6, (105, 113, 123)),
    (7, (29, 186, 168)),
    (8, (224, 218, 198)),
)
ARMOUR, CORE, ENGINE, SENSOR = 1, 2, 3, 5


# Higher-resolution sheets cover both sides and use authored finishes 9..15.
RUBBER, STEEL, IVORY = 4, 6, 8
ENAMEL, COPPER, SMOKED, DISPLAY, ALLOY, SLATE = range(9, 15)
DETAIL_PANEL = 720


def material(rgb):
    r, g, b = rgb
    if r > g + 40 and r > b + 65:
        return ENAMEL if r >= 195 else COPPER
    if b > r + 24 and g > r + 18:
        return DISPLAY if g >= 164 and b >= 180 else SMOKED
    light = (r + 2 * g + b) // 4
    if light >= 174 and r >= b + 12:
        return IVORY
    if light >= 164:
        return ALLOY
    if light >= 106:
        return STEEL
    if light >= 62:
        return SLATE
    return 2 if light >= 31 else RUBBER


def panel_grid(pixels, stride, edge, panel, size, classify, label, tiles=None):
    origin = (panel // (stride // edge)) * edge * stride + panel % (stride // edge) * edge

    def pixel(x, y):
        return pixels[origin + y * stride + x]

    border = ([pixel(x, y) for y in (0, edge - 1) for x in range(edge)]
              + [pixel(x, y) for x in (0, edge - 1) for y in range(edge)])
    red, green, blue = (median_low(channel) for channel in zip(*border))
    key_red, key_blue = red - green, blue - green
    if min(key_red, key_blue) < 110:
        raise ValueError(f"{label}: expected a magenta backdrop in panel {panel + 1}")
    threshold = min(key_red, key_blue) // 4
    tolerance = 48 * max(key_red, key_blue)

    def keyed(rgb):
        r, g, b = rgb
        dr, db = r - g, b - g
        return min(dr, db) >= threshold and abs(dr * key_blue - db * key_red) <= tolerance

    # A generated view can straddle the mathematical third by a few pixels.
    # Split on a complete column of key colour near each expected gutter.
    left, right = 0, edge - 1
    if stride == 3 * edge:
        def divider(x):
            for delta in sorted(range(-edge // 10, edge // 10 + 1), key=abs):
                if all(keyed(pixel(x + delta, y)) for y in range(edge)):
                    return x + delta
            raise ValueError(f"{label}: no clear gutter between views")
        if panel:
            left = divider(0)
        if panel < 2:
            right = divider(edge)
    bounds = []
    for y in range(edge):
        row = [x for x in range(left, right + 1) if not keyed(pixel(x, y))]
        if row:
            bounds.append((row[0], row[-1], y))
    if not bounds:
        raise ValueError(f"{label}: empty silhouette in panel {panel + 1}")
    x0 = min(a for a, _, _ in bounds)
    x1 = max(b for _, b, _ in bounds)
    y0, y1 = bounds[0][2], bounds[-1][2]
    if x0 == left or y0 == 0 or x1 == right or y1 == edge - 1:
        raise ValueError(f"{label}: panel {panel + 1} needs magenta padding on all sides")
    width, height = x1 - x0 + 1, y1 - y0 + 1

    return sample_grid(pixel, keyed, (x0, y0, width, height), size, classify, tiles)


def sample_grid(pixel, keyed, bounds, size, classify, tiles):
    x0, y0, width, height = bounds
    cols, rows = size

    def sample(u, v, factor):
        # Both subtiles and the physical silhouette use the same normalized
        # bounds. Read the source once and supersample at cell centres.
        return [
            pixel(x0 + (6 * u + dx) * width // (6 * factor * cols),
                  y0 + (6 * v + dy) * height // (6 * factor * rows))
            for dy in (1, 3, 5) for dx in (1, 3, 5)
        ]

    def vote(hits):
        counts = Counter(hits)
        if classify is material:
            for code in (DISPLAY, ENAMEL, COPPER):
                if counts[code] * 3 >= len(hits):
                    return code
        return counts.most_common(1)[0][0]

    def cell(u, v):
        if tiles is None:
            hits = [classify(rgb) for rgb in sample(u, v, 1) if not keyed(rgb)]
            return vote(hits) if len(hits) >= 5 else 0
        groups = [[rgb for rgb in sample(2*u + du, 2*v + dv, 2) if not keyed(rgb)]
                  for dv in (0, 1) for du in (0, 1)]
        rgb = [color for group in groups for color in group]
        if len(rgb) < 19:
            return 0
        main = vote([classify(color) for color in rgb])
        # A reflection can go almost black on a dark blue pane. Only
        # reconsider dark cells with a measurable blue-green cast.
        if main in (RUBBER, 2) and sum(b >= r + 10 and g >= r + 7 for r, g, b in rgb) * 2 >= len(rgb):
            shadows.add((u, v))
        codes = []
        for k, group in enumerate(groups):
            hits = [classify(color) for color in group]
            code = vote(hits) if len(hits) >= 5 else main
            codes.append(code)
            if code != main and hits.count(code) * 3 < 2 * len(hits):
                weak.add((2*u + k % 2, 2*v + k // 2))
        if len(set(codes)) > 1:
            tiles[u, v] = tuple(codes)
        return main

    shadows, weak = set(), set()
    grid = [[cell(u, v) for u in range(cols)] for v in range(rows)]
    if tiles is not None:
        refine_panel(grid, tiles, shadows, weak)
    return grid


def refine_panel(grid, tiles, shadows, weak):
    rows, cols = len(grid), len(grid[0])

    def pane(u, v):
        return 0 <= u < cols and 0 <= v < rows and grid[v][u] == SMOKED

    # Bridge short reflections inside glazing. Stop at any opaque detail.
    # Require glass on both sides of each axis, keeping trim and mullions.
    def reaches_glass(u, v, dx, dy):
        for _ in range(5):
            u, v = u + dx, v + dy
            if (u, v) not in shadows:
                return pane(u, v)
        return False

    fill = [(u, v) for u, v in shadows
            if all(reaches_glass(u, v, dx, dy)
                   for dx, dy in ((1, 0), (-1, 0), (0, 1), (0, -1)))]
    for u, v in fill:
        grid[v][u] = SMOKED
        tiles.pop((u, v), None)

    def at(x, y):
        if 0 <= x < 2*cols and 0 <= y < 2*rows:
            codes = tiles.get((x // 2, y // 2))
            return codes[(y % 2)*2 + x % 2] if codes else grid[y // 2][x // 2]

    # Remove unsupported mixed samples. Fine continuous diagonal lines
    # and strongly classified single rivets survive. Read an immutable pass.
    changes = {}
    for x, y in weak:
        uv = x // 2, y // 2
        if uv not in tiles:
            continue
        code = at(x, y)
        if any(at(x + dx, y + dy) == code for dx, dy in product((-1, 0, 1), repeat=2) if dx or dy):
            continue
        codes = changes.setdefault(uv, list(tiles[uv]))
        codes[(y % 2)*2 + x % 2] = grid[y // 2][x // 2]
    for uv, codes in changes.items():
        if len(set(codes)) > 1:
            tiles[uv] = tuple(codes)
        else:
            del tiles[uv]


def read_views(path, size, read_rgb, detailed=False, tiles=None):
    nx, ny, nz = size
    edge = DETAIL_PANEL if detailed else PANEL
    pixels = read_rgb(path, 3 * edge, edge)

    def basic(rgb):
        return min(PALETTE, key=lambda p: sum((a - b) ** 2 for a, b in zip(rgb, p[1])))[0]

    views = []
    for panel, dims in enumerate(((nz, ny), (nx, ny), (nx, nz))):
        sub = {} if detailed else None
        views.append(panel_grid(pixels, 3 * edge, edge, panel, dims,
                                material if detailed else basic, path.name, sub))
        if tiles is not None:
            tiles.append(sub)
    return views


def tile_at(tiles, size, i, u, v):
    # Reverse sheets are mirrored in the registered voxel frame. Reflect the
    # quadrant order too, so lettering and seams aren't reversed per cell.
    if not tiles:
        return None
    if i < 3 or len(tiles) == 3:
        return tiles[i % 3].get((u, v))
    nx, _, nz = size
    if i < 5:
        codes = tiles[i].get(((nz if i == 3 else nx) - 1 - u, v))
        return codes and (codes[1], codes[0], codes[3], codes[2])
    codes = tiles[i].get((u, nz - 1 - v))
    return codes and (codes[2], codes[3], codes[0], codes[1])


# Projection order (front, side, top, rear, other side, underside) to the
# renderer's signed axis order (+X, -X, +Y, -Y, +Z, -Z).
FACE = (0, 5, 2, 1, 4, 3)


def packed_records(text, stride, volume):
    """Match RangeBody's sorted ASCII hex records before indexing cell arrays."""
    if (stride not in (6, 10) or not isinstance(text, str) or len(text) % stride
            or len(text) > len(volume) * stride):
        raise ValueError("invalid shape or paint record length")
    previous = -1
    for offset in range(0, len(text), stride):
        record = text[offset:offset + stride]
        if any(c not in "0123456789abcdefABCDEF" for c in record):
            raise ValueError("invalid hex record")
        i = int(record[:5], 16)
        if i <= previous or i >= len(volume) or not volume[i]:
            raise ValueError("unordered, duplicate or unoccupied cell record")
        if stride == 6:
            if record[5] not in "12345":
                raise ValueError("invalid cut record")
        elif record[5] not in "012345" or "0" in record[6:]:
            raise ValueError("invalid paint record")
        previous = i
        yield i, record[5:]


def protect_shapes(size, volume, cuts, protected):
    """Protect both a slope and its support during each interior pass."""
    nx, ny, _ = size
    for i, _ in packed_records(cuts, 6, volume):
        if (i // nx) % ny == 0 or not volume[i - nx]:
            raise ValueError("unsupported slope")
        protected[i] = protected[i - nx] = 1


def compare_views(size, volume, micro, views, tiles, *, positive_side=False):
    """Match the compiled surface to each registered image, before lighting."""
    nx, ny, nz = size
    marks = {}
    for index, tile in packed_records(micro, 10, volume):
        marks[index] = (int(tile[0]), tuple(int(c, 16) for c in tile[1:]))

    for i, grid in enumerate(views):
        width, height = len(grid[0]), len(grid)
        # One closest material in each direction, in common model coordinates.
        depth = (nx, nz, ny)[i % 3]
        view = 4 if i == 1 and positive_side else i
        step = (-1, nx*ny, -nx, 1, -nx*ny, nx)[view]
        source, result = bytearray(), bytearray()
        for v, row in enumerate(grid):
            for u, code in enumerate(row):
                start = ((u*ny + ny-1-v)*nx + nx-1, (ny-1-v)*nx + u,
                         (v*ny + ny-1)*nx + u, (u*ny + ny-1-v)*nx,
                         ((nz-1)*ny + ny-1-v)*nx + u, v*ny*nx + u)[view]
                end = start + step*depth
                hit = next((p for p in range(start, end, step) if volume[p]), None)
                face, samples = marks.get(hit, (None, None))
                main = volume[hit] >> 4 if hit is not None else 0
                expected = tile_at(tiles, size, i, u, v) if tiles else None
                for buf, codes in ((source, expected or (code,)*4),
                                   (result, samples if face == FACE[view] else (main,)*4)):
                    buf.extend((codes[0]*16 + codes[1], codes[2]*16 + codes[3]))
        yield width, height, source, result


def register_lights(surface, edges, views, reverse):
    # A shallow front lamp can also be visible from above, where the sheet
    # only shows the panel behind it. Keep connected light markings across
    # the whole cell, including the riser. Never promote isolated highlights.
    for cell, candidates in edges.items():
        for candidate in sorted(candidates):
            _, _, side, u, v = candidate
            if projected_material(views, reverse, side, u, v) != DISPLAY:
                continue
            image = (reverse if side >= 3 else views)[side % 3]
            if any(0 <= a < len(image[0]) and 0 <= b < len(image) and image[b][a] == DISPLAY
                   for a, b in ((u-1, v), (u+1, v), (u, v-1), (u, v+1))):
                surface[cell] = candidate
                break


def fit_corner(cell, size, solid, candidates, views, reverse, tiles):
    """One volume colour and one detailed face. Minimise lost samples at sharp folds."""
    def continues(i, j):
        inner = shift(cell, INWARD[i])
        return inner in solid and shift(inner, INWARD[j], -1) not in solid

    primary = min(candidates)[2]
    faces = []
    for _, _, i, u, v in sorted(candidates):
        if i != primary and not (continues(i, primary) and continues(primary, i)):
            continue
        colour = projected_material(views, reverse, i, u, v)
        if not colour:
            continue
        detail = tile_at(tiles, size, i, u, v)
        faces.append((i, detail or (colour,) * 4))
    if len(faces) < 2:
        return None

    # Try storing each panel as the detailed one. The mode of all remaining
    # subcells is the optimal shared base. Stable order breaks ties.
    best = None
    for side, samples in faces:
        rest = Counter(c for i, group in faces if i != side for c in group)
        base, kept = rest.most_common(1)[0]
        if best is None or kept > best[0]:
            best = kept, base, side, samples
    return best[1:]


def encode_tiles(size, solid, surface, finishes, edges, locked, original, painted, replacement):
    views, reverse, tiles = original
    paint, reverse_paint, paint_tiles = replacement
    nx, ny, _ = size
    records = []
    for cell, (_, _, i, u, v) in surface.items():
        if cell not in solid:
            continue
        source = paint_tiles if cell in painted else tiles
        codes = tile_at(source, size, i, u, v)
        main = finishes.get(cell)
        fit = None
        if locked and cell in edges:
            if cell not in painted:
                fit = fit_corner(cell, size, solid, edges[cell], views, reverse, tiles)
            elif reverse_paint is not None:
                fit = fit_corner(cell, size, solid, edges[cell], paint, reverse_paint, paint_tiles)
        if fit:
            finishes[cell], i, codes = fit
            if codes == (finishes[cell],)*4:
                continue
        elif main == SMOKED:
            # Glass is a continuous sheet. Retain the frame at full cell
            # resolution and avoid turning painted reflections into lamps.
            continue
        # A plain primary face needs no subtiles. At a real corner we
        # can then register the other panel's colours on its own face.
        # Both faces must continue inward along the other panel. A stair
        # riser fails this test, so slopes retain a continuous finish.
        if not locked and not codes and cell not in painted and cell in edges:
            for _, _, other, a, b in sorted(edges[cell]):
                if other % 3 == i % 3:
                    continue
                left = surface.get(shift(cell, INWARD[i]))
                right = surface.get(shift(cell, INWARD[other]))
                if not left or not right or left[2] != other or right[2] != i:
                    continue
                second = projected_material(views, reverse, other, a, b)
                candidate = tile_at(tiles, size, other, a, b) or (second,) * 4
                if second and candidate != (main,) * 4:
                    codes, i = candidate, other
                    break
        if not codes:
            continue
        x, y, z = cell
        index = (z * ny + y) * nx + x
        records.append(f"{index:05x}{FACE[i]}" + "".join(f"{c:x}" for c in codes))
    return "".join(sorted(records))


AIR, WALL, MACHINE, CONSOLE, SEAT, RACK = range(1, 7)


def deck_code(rgb):
    r, g, b = rgb
    if r > b + 65 and r > g + 28:
        return MACHINE
    if b > r + 65:
        return CONSOLE if g > 155 else SEAT
    return WALL if g > 215 else RACK if g > 95 else AIR


def read_deck(pixels, panel, dims):
    grid = panel_grid(pixels, 2 * PANEL, PANEL, panel, dims, deck_code, "deck atlas")
    return validate_deck(grid)


def validate_deck(grid):
    counts = Counter(code for row in grid for code in row)
    n = sum(counts.values())
    if not n // 10 <= counts[AIR] <= 9 * n // 10 or not counts[WALL]:
        raise ValueError("deck needs black circulation space and white walls")
    if not any(counts[k] for k in (MACHINE, CONSOLE, SEAT, RACK)):
        raise ValueError("deck has no equipment")
    return grid



def register_reverse(views, reverse):
    # Rear and right elevation look in the opposite direction. On the
    # underside X still points right, so the vertical axis is reversed.
    registered = [[row[::-1] for row in panel] for panel in reverse[:2]]
    registered.append(list(reversed(reverse[2])))
    check_projection(views, registered, "reverse pass", 78)
    return registered


def connected(solid):
    unvisited = set(solid)
    largest = set()
    for start in sorted(solid):
        if start not in unvisited:
            continue
        component = {start}
        todo = [start]
        unvisited.remove(start)
        while todo:
            x, y, z = todo.pop()
            for neighbor in ((x - 1, y, z), (x + 1, y, z), (x, y - 1, z),
                             (x, y + 1, z), (x, y, z - 1), (x, y, z + 1)):
                if neighbor in unvisited:
                    unvisited.remove(neighbor)
                    component.add(neighbor)
                    todo.append(neighbor)
        if len(component) > len(largest):
            largest = component
    if len(largest) * 100 < len(solid) * 95:
        raise ValueError("the views produce disconnected pieces; regenerate a connected object")
    return largest


def check_projection(expected, candidate, label, percent):
    for i, (a, b) in enumerate(zip(expected, candidate), 1):
        common = union = 0
        for row_a, row_b in zip(a, b):
            for x, y in zip(row_a, row_b):
                common += bool(x and y)
                union += bool(x or y)
        if not union or common * 100 < union * percent:
            raise ValueError(f"{label}: silhouette mismatch in panel {i} (minimum {percent}% overlap)")


def project(x, y, z, ny):
    return ((z, ny - 1 - y), (x, ny - 1 - y), (x, z))


def seats(solid, edge, target):
    offsets = list(product(range(edge), repeat=3))
    for corner in sorted(solid, key=lambda p: (sum((a - b) ** 2 for a, b in zip(p, target)), p)):
        x, y, z = corner
        cube = [(x + dx, y + dy, z + dz) for dx, dy, dz in offsets]
        if all(cell in solid for cell in cube):
            return cube
    raise ValueError(f"generated hull has no room for a {edge}-cell subsystem")


# Directions point inwards. Opposite views are an optional independent pass.
INWARD = ((-1, 0, 0), (0, 0, 1), (0, -1, 0), (1, 0, 0), (0, 0, -1), (0, 1, 0))


def surface_map(solid, ny, count, edges=None):
    hits = [{} for _ in range(count)]
    for cell in solid:
        x, y, z = cell
        coords = project(x, y, z, ny)
        for i, rays in enumerate(hits):
            uv = coords[i % 3]
            depth = (x, -z, y, -x, z, -y)[i]
            previous = rays.get(uv)
            if previous is None or depth > previous[0]:
                rays[uv] = depth, cell

    # A shallow slope takes its colour from above, avoiding stripes.
    result = {}
    for i, rays in enumerate(hits):
        for (u, v), (depth, cell) in rays.items():
            neighbors = (rays.get(p) for p in ((u - 2, v), (u + 2, v), (u, v - 2), (u, v + 2)))
            variation = sum(abs(depth - other[0]) if other is not None else 2 for other in neighbors)
            choice = (variation, -(i % 3), i, u, v)
            if edges is not None and cell in result:
                edges.setdefault(cell, [result[cell]]).append(choice)
            if cell not in result or choice < result[cell]:
                result[cell] = choice
    return result


def shift(cell, direction, steps=1):
    x, y, z = cell
    dx, dy, dz = direction
    return x + dx * steps, y + dy * steps, z + dz * steps


def projected_material(views, reverse, i, u, v):
    if i >= 3 and reverse is not None:
        return reverse[i - 3][v][u] or views[i - 3][v][u]
    return views[i % 3][v][u]


def relief(solid, surface, views, reverse):
    finishes = {}
    cuts = {}
    dark = (RUBBER, 2, SMOKED)
    for cell, (_, _, i, u, v) in surface.items():
        finishes[cell] = projected_material(views, reverse, i, u, v)

    def crosses_step(cell, normal, tangent, side):
        # A long tread can contain an apparently flat centre. Walk out
        # through the dark patch until its first height change or boundary.
        for n in range(1, 9):
            p = shift(cell, tangent, n)
            if p in surface and surface[p][2] == side and finishes[p] in dark:
                continue
            for offset in (-1, 1):
                q = shift(p, normal, offset)
                if q in surface and surface[q][2] == side and finishes[q] in dark:
                    return True
            return False
        return False

    for cell, (_, _, i, u, v) in surface.items():
        if finishes[cell] not in dark or cell[1] == 0:
            continue
        direction = INWARD[i]
        # A step on a slope can expose both a riser and a tread. Cutting
        # only the treads there creates a row of false slots across glass.
        # Require a full coplanar ring and a coherent dark feature.
        tangents = [d for d in INWARD if not any(a and b for a, b in zip(d, direction))]
        plane = [shift(cell, d) for d in tangents]
        if any(p not in surface or surface[p][2] != i for p in plane):
            continue
        if not any(finishes[p] in dark for p in plane):
            continue
        if any(crosses_step(cell, direction, d, i) for d in tangents):
            continue
        # Cut only on a continuous surface. Preserve silhouette edges and the
        # footprint, with at least two cells of backing behind the recess.
        outward = tuple(-a for a in direction)
        if not all(shift(cell, d) in solid for d in INWARD if d != outward):
            continue
        if all(shift(cell, direction, n) in solid for n in (1, 2, 3)):
            cuts[cell] = shift(cell, direction)
    for cell, inset in sorted(cuts.items()):
        if inset not in surface:
            solid.remove(cell)
            finishes[inset] = finishes.pop(cell)

    # Recesses expose fresh side faces. Extend the nearest finish to their
    # returns so steps on glazed slopes don't reveal bands of bare steel.
    returns = {}
    for cell in solid - finishes.keys():
        neighbors = [shift(cell, d) for d in INWARD]
        if all(p in solid for p in neighbors):
            continue
        colors = [finishes[p] for p in neighbors if p in finishes]
        if colors:
            returns[cell] = SMOKED if SMOKED in colors else Counter(colors).most_common(1)[0][0]
    finishes.update(returns)
    return finishes


def furnishing(plan, u, v, level, height, compact=False):
    # Return None for empty air. The bottom layer is a load-bearing deck.
    code = plan[v][u]

    def same(x, z):
        return 0 <= z < len(plan) and 0 <= x < len(plan[z]) and plan[z][x] == code

    edge = not all((same(u - 1, v), same(u + 1, v), same(u, v - 1), same(u, v + 1)))
    if level == 0:
        if code != AIR:
            return STEEL
        if edge:
            return ALLOY if (u + v) % 6 < 4 else SLATE
        return SLATE if u % 8 and v % 8 else 2
    if code == WALL:
        if level == 1 or level == height - 1:
            return STEEL
        return SLATE if level == height // 2 else IVORY
    if code == MACHINE:
        top = max(2, height * 2 // 3)
        if level == 1:
            return 2
        if level < top:
            return COPPER if edge or level == top - 1 else SLATE
        if level == top:
            return ENAMEL if edge else 2
        if level == top + 1 and not edge and u % 3 != 0:
            return ALLOY
    if code == RACK and level <= height * 3 // 4:
        if edge and (u + v) % 5 == 0:
            return DISPLAY if level % 4 == 2 else SLATE
        return STEEL if level % 3 == 1 else 2
    if compact and code == SEAT and not any(same(x,z) for x,z in
            ((u-1,v),(u+1,v),(u,v-1),(u,v+1))):
        if level <= height//3:
            return 2 if level == 1 else SMOKED
        return None
    if code == SEAT:
        back = not same(u - 1, v)
        top = height // 2 if back else max(1, height // 4)
        if level <= top:
            if level == 1:
                return 2
            return ALLOY if back and level == top else SMOKED
    if code == CONSOLE:
        top = height // 3
        if level < top:
            return 2 if level == 1 else SLATE
        if level == top:
            if compact and edge:
                # A one-cell-wide desk has no inset face. Put the screen
                # between its end caps, even on a two-pixel console.
                for dx,dz in ((1,0),(0,1)):
                    if same(u+dx,v+dz) and (same(u-dx,v-dz) or not same(u+2*dx,v+2*dz)):
                        return DISPLAY
                if not any(same(x,z) for x,z in ((u-1,v),(u+1,v),(u,v-1),(u,v+1))):
                    return DISPLAY
            if edge:
                return ENAMEL if (u + v) % 7 == 0 else ALLOY
            return DISPLAY if (u + v) % 4 else SMOKED
    return None



def build_decks(solid, finishes, decks, compact=False):
    hull = solid.copy()
    machinery = set()
    for (x0, y0, z0), (_, y1, _), plan in decks:
        empty = fixtures = 0
        for v, row in enumerate(plan):
            for u, code in enumerate(row):
                if not code:
                    continue
                for y in range(y0, y1):
                    cell = (x0 + u, y, z0 + v)
                    if cell not in hull or not all(shift(cell, d, n) in hull
                                                   for d in INWARD for n in (1, 2)):
                        continue
                    finish = furnishing(plan, u, v, y - y0, y1 - y0, compact)
                    if finish is None:
                        solid.remove(cell)
                        empty += 1
                    else:
                        finishes[cell] = finish
                        if code == MACHINE and y > y0:
                            machinery.add(cell)
                        if code not in (AIR, WALL) and y > y0:
                            fixtures += 1
        if not empty or not fixtures:
            raise ValueError(f"deck at y={y0} does not fit inside the shell")
    return machinery


def hull(size, views):
    nx, ny, nz = size
    solid = connected({
        (x, y, z) for x, y, z in product(range(nx), range(ny), range(nz))
        if all(rows[v][u] for rows, (u, v) in zip(views, project(x, y, z, ny)))
    })
    if not solid or min(p[1] for p in solid) != 0:
        raise ValueError("orthographic views do not meet at the base of the object")

    actual = [[[0] * len(row) for row in view] for view in views]
    for cell in solid:
        for i, (u, v) in enumerate(project(*cell, ny)):
            actual[i][v][u] = 1
    check_projection(views, actual, "reconstructed body", 78)
    return solid


def carve_depth(solid, surface, edges, finishes, depth, offsets, voids, priority=(), ramps=None, decks=()):
    """Apply registered recesses, keeping the support plane and every silhouette ray."""
    applied = [bytearray(len(panel)*len(panel[0])) for panel in depth]
    protected = (set(finishes) - surface.keys()) | voids
    reserved = set()
    cuts = {}
    counts = [Counter() for _ in range(3)]
    for x, y, z in solid:
        for i, uv in enumerate(((z, y), (x, y), (x, z))):
            counts[i][uv] += 1

    # Resolve competing recesses on a fitted roof before the wall trim,
    # keeping the same backing and silhouette checks in both cases.
    order = (lambda pair: (pair[0] not in priority, pair[0])) if priority else None
    ordered = sorted(surface.items(), key=order)
    # Reserve the original depth pass before attempting normal-driven cuts.
    for extra, (cell, choice) in product((False, True) if ramps else (False,), ordered):
        if cell[1] == 0 or finishes.get(cell) == DISPLAY:
            continue
        candidates = sorted(edges.get(cell, [choice]))
        for _, _, side, u, v in candidates:
            if ramps and ((u, v) in ramps[side]) != extra:
                continue
            panel = depth[side]
            amount = panel[v][u] - 1
            if amount <= 0 or side == 5:
                continue
            # At a shared ridge, only extend a broad recess already present
            # on both sides of the step. Preserve narrow trim and corner posts.
            if cell in edges and any(
                not (0 <= a < len(panel[0]) and 0 <= b < len(panel) and panel[b][a] > 1
                     and (extra or not ramps or (a, b) not in ramps[side]))
                for a, b in ((u-1, v), (u+1, v), (u, v-1), (u, v+1))
            ):
                continue
            normal = INWARD[side]
            column = [shift(cell, normal, k) for k in range(amount+2)]
            # Keep exposed sidewall finishes outside authored decks as well.
            if extra and any(all(a-1 <= q <= b for a, q, b in zip(lo, p, hi))
                             for lo, hi, _ in decks for p in column[:amount]):
                continue
            if any(p not in solid or p in protected or p in reserved or p[1] == 0
                   for p in column):
                continue
            # Do not open the side of another compartment. Existing exterior
            # air beside a rounded shoulder is allowed.
            if protected and any(shift(p, d, n) in protected for p in column[:amount]
                                 for d in INWARD for n in (1, 2)):
                continue
            rays = [Counter() for _ in range(3)]
            for x, y, z in column[:amount]:
                for i, uv in enumerate(((z, y), (x, y), (x, z))):
                    rays[i][uv] += 1
            if any(counts[i][uv] <= n for i in range(3) for uv, n in rays[i].items()):
                continue
            for i in range(3):
                counts[i].subtract(rays[i])
            reserved.update(column)
            cuts[cell] = column[:amount], column[amount], side, u, v
            break
    if ramps:
        # Reservations and deck clearance can break a broad strip into pinholes.
        # Only commit connected runs of at least three surviving normal samples.
        pending = {(i, u, v): cell for cell, (_, _, i, u, v) in cuts.items() if (u, v) in ramps[i]}
        while pending:
            start, cell = pending.popitem()
            component, cells = [start], [cell]
            for i, u, v in component:
                for key in ((i, u+1, v), (i, u-1, v), (i, u, v+1), (i, u, v-1)):
                    if key in pending:
                        component.append(key)
                        cells.append(pending.pop(key))
            if len(cells) < 3:
                for cell in cells:
                    del cuts[cell]
    for removed, inset, side, u, v in cuts.values():
        solid.difference_update(removed)
        applied[side][v*len(depth[side][0])+u] = len(removed)
    if cuts and len(connected(solid)) != len(solid):
        raise ValueError("depth pass disconnected the body, use shallower recesses")
    if offsets is not None:
        offsets.extend(applied)
    return cuts


def reconstruction(size, views, core_size, mobile, paint=None, boxes=(), *,
                   detailed=False, decks=(), cut=None, reverse=None, reverse_paint=None,
                   tiles=(), paint_tiles=(), micro=None, locked=False, depth=None, offsets=None, priority=(), ramps=None,
                   geometry=None, lining=None, decals=None):
    nx, ny, nz = size
    solid = hull(size, views) if geometry is None else set(geometry)
    if reverse is not None:
        reverse = register_reverse(views, reverse)
    surfaces = 6 if reverse is not None else 5 if detailed else 3
    edges = {}
    surface = surface_map(solid, ny, surfaces, edges if locked else None)
    if locked:
        register_lights(surface, edges, views, reverse)
        finishes = {cell: projected_material(views, reverse, i, u, v)
                    for cell, (_, _, i, u, v) in surface.items()}
    elif detailed:
        finishes = relief(solid, surface, views, reverse)
        if paint is not None or tiles:
            surface = surface_map(solid, ny, surfaces, edges)
    else:
        finishes = {cell: views[i][v][u] for cell, (_, _, i, u, v) in surface.items()}
    painted = set()
    shell = solid.copy() if decks and depth is not None else set()
    machinery = build_decks(solid, finishes, decks, compact=geometry is not None) if decks else set()
    if depth is not None:
        cuts = carve_depth(solid, surface, edges, finishes, depth, offsets, shell - solid, priority, ramps, decks)
        previous = surface
        edges = {}
        surface = surface_map(solid, ny, surfaces, edges)
        register_lights(surface, edges, views, reverse)
        # Reproject the displaced region only. Changes in neighbouring
        # depths must not flip the texture basis of an untouched slope.
        for cell in previous:
            if cell in solid:
                surface[cell] = previous[cell]
            else:
                del finishes[cell]
        for removed, inset, side, u, v in cuts.values():
            surface[inset] = (0, -(side % 3), side, u, v)
            for p in removed:
                for d in INWARD:
                    wall = shift(p, d)
                    if wall in solid and wall not in surface:
                        finishes.setdefault(wall, SLATE)
        for cell, (_, _, i, u, v) in surface.items():
            finishes[cell] = projected_material(views, reverse, i, u, v)
    if lining:
        finishes.update(lining)
    if paint is not None:
        check_projection(views, paint, "paint pass", 78)
        if reverse_paint is not None:
            reverse_paint = register_reverse(views, reverse_paint)
        for cell, (_, _, i, u, v) in surface.items():
            if i >= 3 and reverse is not None and reverse_paint is None:
                continue
            color = projected_material(paint, reverse_paint, i, u, v)
            if color and any(all(a <= p < b for a, p, b in zip(lo, cell, hi)) for lo, hi in boxes):
                finishes[cell] = color
                painted.add(cell)
    if cut is not None:
        axis, at = (1, cut) if isinstance(cut, int) else cut
        solid = {cell for cell in solid if cell[axis] < at}
    if detailed or decks or cut is not None:
        component = connected(solid)
        if geometry is not None and cut is None and len(component) != len(solid):
            raise ValueError("a sectioned body lost connectivity after detailing")
        solid = component
    if tiles and (locked or micro is not None):
        if lining:
            surface = {p:c for p,c in surface.items() if p in painted or p not in lining}
        records = encode_tiles(size, solid, surface, finishes, edges, locked,
                               (views, reverse, tiles), painted, (paint, reverse_paint, paint_tiles))
        if decals:
            entries = [records[n:n+10] for n in range(0,len(records),10)]
            for p, (face,codes) in decals.items():
                if p in solid and p not in painted:
                    x,y,z = p
                    index = (z*ny+y)*nx+x
                    entries.append(f"{index:05x}{face}" + "".join(f"{c:x}" for c in codes))
            records = "".join(sorted(entries))
        if micro is not None:
            micro.append(records)
    return encode_body(size, solid, finishes, core_size, mobile, machinery)


def front_roles(size, v, core_size):
    # Assign all functional cells in the fixed half without altering occupancy or paint.
    nx, ny, _ = size
    front = {}
    for i, c in enumerate(v):
        j, x = divmod(i, nx)
        z, y = divmod(j, ny)
        if c and x >= nx // 2 + nx // 10:
            front[x, y, z] = c >> 4
    roles, fuel = encode_body(size, set(front), front, core_size, True)
    result = bytes(r or ((c & 240) | ARMOUR if c else 0) for c, r in zip(v, roles))
    assert all(c >> 4 == r >> 4 for c, r in zip(v, result))
    return result, fuel


def encode_body(size, solid, finishes, core_size, mobile, machinery=None):
    """Assign simulation roles to existing cells, never grow a body to fit them."""
    nx, ny, nz = size
    roles = {}
    core = seats(solid, core_size, (nx // 2, ny // 3, nz // 2))
    roles.update(dict.fromkeys(core, CORE))
    fuel = None
    if mobile:
        target = (nx // 4, ny // 3, nz // 2)
        available = solid - roles.keys()
        if machinery:
            engine = seats(machinery & available, 2, target)
        else:
            engine = seats(available, 2, target)
        roles.update(dict.fromkeys(engine, ENGINE))
        fuel = engine[0]
        roofs = {}
        for x, y, z in solid:
            roofs[x, z] = max(y, roofs.get((x, z), -1))
        surface = [(x, y, z) for (x, z), y in roofs.items() if (x, y, z) not in roles]
        if not surface:
            raise ValueError("generated hull has no exposed sensor position")
        sensor = min(surface, key=lambda p: ((p[0] - 3 * nx // 4) ** 2
                                             + (p[2] - nz // 2) ** 2 - p[1], p))
        roles[sensor] = SENSOR

    voxels = bytearray(nx * ny * nz)
    for (x, y, z) in solid:
        cell = (x, y, z)
        voxels[(z * ny + y) * nx + x] = finishes.get(cell, 6) << 4 | roles.get(cell, ARMOUR)
    return bytes(voxels), fuel
