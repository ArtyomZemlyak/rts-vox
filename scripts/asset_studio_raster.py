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


# Higher-resolution sheets cover both sides and use authored finishes 9..14.
RUBBER, STEEL, IVORY = 4, 6, 8
ENAMEL, COPPER, SMOKED, DISPLAY, ALLOY, SLATE = range(9, 15)
DETAIL_PANEL = 448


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


def panel_grid(pixels, stride, edge, panel, size, classify, label):
    cols, rows = size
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

    def sample(u, v):
        samples = [
            pixel(x0 + (6 * u + dx) * width // (6 * cols),
                  y0 + (6 * v + dy) * height // (6 * rows))
            for dy in (1, 3, 5) for dx in (1, 3, 5)
        ]
        hits = [rgb for rgb in samples if not keyed(rgb)]
        if len(hits) < 5:
            return 0
        counts = Counter(map(classify, hits))
        if classify is material:
            # Preserve thin luminous lines and coloured piping over a mostly neutral panel.
            for code in (DISPLAY, ENAMEL, COPPER):
                if counts[code] >= 3:
                    return code
        return counts.most_common(1)[0][0]

    return [[sample(u, v) for u in range(cols)] for v in range(rows)]


def read_views(path, size, read_rgb, detailed=False):
    nx, ny, nz = size
    edge = DETAIL_PANEL if detailed else PANEL
    pixels = read_rgb(path, 3 * edge, edge)

    def basic(rgb):
        return min(PALETTE, key=lambda p: sum((a - b) ** 2 for a, b in zip(rgb, p[1])))[0]

    return [panel_grid(pixels, 3 * edge, edge, panel, dims, material if detailed else basic, path.name)
            for panel, dims in enumerate(((nz, ny), (nx, ny), (nx, nz)))]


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


def surface_map(solid, ny, count):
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
    for cell, (_, _, i, u, v) in surface.items():
        code = projected_material(views, reverse, i, u, v)
        finishes[cell] = code
        if code not in (RUBBER, 2, SMOKED) or cell[1] == 0:
            continue
        direction = INWARD[i]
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


def furnishing(plan, u, v, level, height):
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
            if edge:
                return ENAMEL if (u + v) % 7 == 0 else ALLOY
            return DISPLAY if (u + v) % 4 else SMOKED
    return None



def build_decks(solid, finishes, decks):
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
                    finish = furnishing(plan, u, v, y - y0, y1 - y0)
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


def reconstruction(size, views, core_size, mobile, paint=None, boxes=(), *,
                   detailed=False, decks=(), cut=None, reverse=None, reverse_paint=None):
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

    if reverse is not None:
        reverse = register_reverse(views, reverse)
    surfaces = 6 if reverse is not None else 5 if detailed else 3
    surface = surface_map(solid, ny, surfaces)
    if detailed:
        finishes = relief(solid, surface, views, reverse)
        if paint is not None:
            surface = surface_map(solid, ny, surfaces)
    else:
        finishes = {cell: views[i][v][u] for cell, (_, _, i, u, v) in surface.items()}
    machinery = build_decks(solid, finishes, decks) if decks else set()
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
    if cut is not None:
        solid = {cell for cell in solid if cell[1] < cut}
    if detailed or decks or cut is not None:
        solid = connected(solid)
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
