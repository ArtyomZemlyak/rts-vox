"""Register repeated round features using the hubs in a generated depth atlas."""
from collections import Counter
import math

try:
    import asset_studio_raster as raster
except ModuleNotFoundError:
    from scripts import asset_studio_raster as raster


def hubs(panel, radius):
    """Only consider compact flush islands inside a complete recessed collar."""
    cells = {(x, y) for y, row in enumerate(panel) for x, code in enumerate(row) if code == 1}
    w, h = len(panel[0]), len(panel)
    result = []
    while cells:
        pts = [cells.pop()]
        for x, y in pts:
            for p in ((x-1, y), (x+1, y), (x, y-1), (x, y+1)):
                if p in cells:
                    cells.remove(p)
                    pts.append(p)
        if not 4 <= len(pts) <= radius**2:
            continue
        xs, ys = zip(*pts)
        width, height = max(xs)-min(xs)+1, max(ys)-min(ys)+1
        if max(width, height) > radius or abs(width-height) > 1 or 2*len(pts) < width*height:
            continue
        cx, cy = sum(xs)/len(pts)+0.5, sum(ys)/len(pts)+0.5
        if min(cx, cy, w-cx, h-cy) < radius:
            continue
        if all(panel[b][a] for x, y in pts for a, b in ((x-1, y), (x+1, y), (x, y-1), (x, y+1))):
            result.append((cx, cy))
    return sorted(result)


def register(depth, sides, count, radius):
    """Fit one pitch to all observations, keeping each centre within one cell."""
    rows = [hubs(depth[i], radius) for i in sides]
    if any(len(row) != count for row in rows):
        raise ValueError(f"radial expected {count} hubs per view, found {[len(r) for r in rows]}")
    cx, cy = [sum(a)/len(a) for a in zip(*(p for row in rows for p in row))]
    step = round(sum(row[-1][0]-row[0][0] for row in rows) / (len(rows)*(count-1)))
    if step < 2*radius:
        raise ValueError("radial hubs overlap")
    centres = [(round(2*cx)/2 + step*(k-(count-1)/2), round(2*cy)/2) for k in range(count)]
    for i, row in zip(sides, rows):
        w, h = len(depth[i][0]), len(depth[i])
        for (x, y), measured in zip(centres, row):
            if (math.dist((x, y), measured) > 1 or min(x, y, w-x, h-y) < radius
                    or any(not depth[i][v][u] for u, v, _, _ in disc(x, y, radius))):
                raise ValueError("radial hubs drift off the grid or intersect the silhouette")
    return rows, centres


def disc(x, y, radius):
    for v in range(int(y-radius), math.ceil(y+radius)):
        for u in range(int(x-radius), math.ceil(x+radius)):
            dx, dy = u+0.5-x, v+0.5-y
            if dx*dx+dy*dy <= radius**2:
                yield u, v, dx, dy


# Approximate lightness by finish, used only to find the blade phase.
LIGHT = {2: 45, raster.RUBBER: 20, raster.STEEL: 135, raster.IVORY: 210,
         raster.ALLOY: 190, raster.SLATE: 82, raster.ENAMEL: 160, raster.COPPER: 100}


def harmonic(samples, radius, value):
    """Dominant angular frequency on the annulus, ignoring hub and frame."""
    band = [(math.atan2(dy, dx), value(c)) for dx, dy, c in samples
            if 0.4*radius <= math.hypot(dx, dy) <= 0.82*radius]
    if not band:
        return None
    mean = sum(v for _, v in band)/len(band)
    scale = sum(abs(v-mean) for _, v in band)
    contrast = max(v for _, v in band)-min(v for _, v in band)
    if not scale or scale < len(band)*contrast*0.15:
        return None

    def score(n):
        x = sum((v-mean)*math.cos(n*a) for a, v in band)
        y = sum((v-mean)*math.sin(n*a) for a, v in band)
        return math.hypot(x, y)/scale, n, math.atan2(y, x)

    strength, n, phase = max(score(k) for k in range(3, min(13, radius*2)))
    return (n, phase) if strength >= 0.3 else None


def mode(counts):
    return min(counts, key=lambda c: (-counts[c], c))


def profile(samples, source, target, radius):
    """Learn ring finishes and blade/valley values from the actual atlas."""
    rings = {}
    sectors = [Counter(), Counter()]
    for dx, dy, c in samples:
        r = math.hypot(dx, dy)
        rings.setdefault(round(2*r), Counter())[c] += 1
        if source and 0.4*radius <= r <= 0.82*radius:
            n, phase = source
            wave = math.cos(n*math.atan2(dy, dx)-phase)
            if abs(wave) > 0.4:
                sectors[wave > 0][c] += 1
    levels = [mode(s) for s in sectors] if all(sectors) else None

    def sample(dx, dy):
        r = math.hypot(dx, dy)
        if levels and target and 0.26*radius <= r <= 0.92*radius:
            n, phase = target
            return levels[math.cos(n*math.atan2(dy, dx)-phase) > 0]
        ring = round(2*r)
        if ring not in rings:
            ring = min(rings, key=lambda i: (abs(i-ring), i))
        return mode(rings[ring])
    return sample


def roof_space(shell, depth, decks):
    """Clearance above the backing of potential facade cuts in model coordinates."""
    roof = shell[2]
    nx, nz, ny = len(roof[0]), len(roof), len(shell[0])
    space = [[y+1 for y in row] for row in roof]
    for (x0, _, z0), (_, ceiling, _), plan in decks:
        for v, row in enumerate(plan):
            for u, code in enumerate(row):
                if code:
                    x, z = x0+u, z0+v
                    space[z][x] = min(space[z][x], roof[z][x]-ceiling+1)
    for i in (0, 1, 3, 4):
        for v, row in enumerate(depth[i]):
            y = ny-1-v
            for u, code in enumerate(row):
                d = shell[i][v][u]
                if code < 2 or d < 0:
                    continue
                x, z = {0: (d, u), 1: (u, nz-1-d), 3: (nx-1-d, u), 4: (u, d)}[i]
                for k in range(code+1):
                    a, _, b = raster.shift((x, y, z), raster.INWARD[i], k)
                    if 0 <= a < nx and 0 <= b < nz:
                        space[b][a] = min(space[b][a], roof[b][a]-y)
    return space


def landing(surface, centres, radius, space, shape):
    """Find the smallest translation that seats each full disc on its own plane."""
    w, h = len(surface[0]), len(surface)
    limit = min(radius+2, 12)
    footprints = [[(u, v, shape(dx, dy)) for u, v, dx, dy in disc(x, y, radius)]
                  for x, y in centres]
    best = None
    delta = range(-limit, limit+1)
    for dx, dy in sorted(((x, y) for x in delta for y in delta), key=lambda p: p[0]**2+p[1]**2):
        blocked = 0
        for footprint in footprints:
            u, v, _ = footprint[len(footprint)//2]
            if not (0 <= u+dx < w and 0 <= v+dy < h):
                break
            level = surface[v+dy][u+dx]
            if level < 0 or any(not (0 <= u+dx < w and 0 <= v+dy < h)
                                or surface[v+dy][u+dx] != level for u, v, _ in footprint):
                break
            blocked += sum(code > 1 and space[v+dy][u+dx] < code+1 for u, v, code in footprint)
        else:
            if not blocked:
                return dx, dy
            if best is None or blocked < best[0]:
                best = blocked, dx, dy
    if best:
        return best[1:]
    raise ValueError("radial could not seat the row on flat panels, regenerate on the grid")


def align(shell, centres, radius, depths, layers, shape, decks):
    """Move the entire top row and relax the displacement outside its frame."""
    surface, depth = shell[2], depths[2]
    dx, dy = landing(surface, centres, radius, roof_space(shell, depths, decks), shape)
    if not (dx or dy):
        return centres
    shifted = [(x+dx, y+dy) for x, y in centres]
    left, right = shifted[0][0]-radius, shifted[-1][0]+radius
    top, bottom = shifted[0][1]-radius, shifted[0][1]+radius
    # A wider transition than the move keeps the mapping monotone.
    span = max(abs(dx), abs(dy))+3
    # A raised tower above both footprints is a separate piece of artwork.
    ceiling = max(surface[v][u] for x, y in centres+shifted
                  for u, v, _, _ in disc(x, y, radius))
    mapping = []
    for v, row in enumerate(surface):
        for u, h in enumerate(row):
            dist = max(0, left-u-0.5, u+0.5-right, top-v-0.5, v+0.5-bottom)
            if not 0 <= h <= ceiling or dist >= span:
                continue
            weight = 1-dist/span
            a, b = round(u-dx*weight), round(v-dy*weight)
            if 0 <= a < len(row) and 0 <= b < len(surface) and 0 <= surface[b][a] <= ceiling:
                mapping.append((u, v, a, b))
    for panel, marks in [(depth, None), *layers]:
        original = [row[:] for row in panel]
        before = marks.copy() if marks is not None else None
        for u, v, a, b in mapping:
            panel[v][u] = original[b][a]
            if before is not None:
                if (a, b) in before:
                    marks[u, v] = before[a, b]
                else:
                    marks.pop((u, v), None)
    return shifted


def fit(size, panels, tiles, depth, sides, count, radius, paint=None, paint_tiles=None, shell=None, decks=()):
    """Panels are in sheet order. Depth and all fitted centres use model coordinates."""
    rows, centres = register(depth, sides, count, radius)
    relief, colours = [], []
    quadrants = ((-0.25, -0.25), (0.25, -0.25), (-0.25, 0.25), (0.25, 0.25))
    # Sample a one-cell margin to remove fragments of the previous rim.
    outer = min(radius+1, (centres[1][0]-centres[0][0])/2)
    for i, row in zip(sides, rows):
        w = len(panels[i][0])
        for x, y in row:
            for u, v, dx, dy in disc(x, y, outer):
                if not (0 <= u < w and 0 <= v < len(depth[i])):
                    continue
                level = depth[i][v][u]
                if not level:
                    continue
                relief.append((dx, dy, level))
                a = w-1-u if i in (3, 4) else u
                codes = raster.tile_at(tiles, size, i, u, v) or (panels[i][v][a],)*4
                for (b, c), finish in zip(quadrants, codes):
                    if finish in LIGHT:
                        colours.append((dx+b, dy+c, finish))
    if not colours:
        raise ValueError("radial hubs have no usable finish")
    geometry = harmonic(relief, radius, lambda c: -c)
    artwork = harmonic(colours, radius, LIGHT.get)
    shape = profile(relief, geometry, geometry, radius)
    if shell is not None:
        layers = [(panels[2], tiles[2])]
        if paint:
            layers.append((paint[2], paint_tiles[2]))
        centres = align(shell, centres, radius, depth, layers, shape, decks)
    material = profile(colours, artwork, geometry, radius)
    for i in sides:
        w = len(panels[i][0])
        for x, y in centres:
            for u, v, dx, dy in disc(x, y, outer):
                if not (0 <= u < w and 0 <= v < len(depth[i])) or depth[i][v][u] == 0:
                    continue
                if math.hypot(dx, dy) > radius:
                    # Keep continuous flush trim. A one-cell gap between two
                    # recesses would otherwise clip the rim on just one side.
                    gap = 0 < u < w-1 and min(depth[i][v][u-1], depth[i][v][u+1]) > 1
                    if geometry or (depth[i][v][u] == 1 and not gap):
                        continue
                a = w-1-u if i in (3, 4) else u
                old = panels[i][v][a]
                old_tile = tiles[i].get((a, v))
                if any(c not in LIGHT for c in old_tile or (old,)):
                    continue
                depth[i][v][u] = shape(dx, dy)
                codes = tuple(material(dx+b, dy+c) for b, c in quadrants)
                if i in (3, 4):
                    codes = codes[1], codes[0], codes[3], codes[2]
                main = mode(Counter(codes))
                targets = [(panels, tiles)]
                if paint and paint[i][v][a] == old and paint_tiles[i].get((a, v)) == old_tile:
                    targets.append((paint, paint_tiles))
                for views, details in targets:
                    views[i][v][a] = main
                    if codes == (main,)*4:
                        details[i].pop((a, v), None)
                    else:
                        details[i][a, v] = codes
    return centres, artwork, geometry
