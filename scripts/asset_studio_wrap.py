"""Wrap horizontal trim sampled from an elevation around a sectioned shell."""

import math
from collections import Counter, defaultdict

try:
    import asset_studio_grid as grid
    import asset_studio_raster as raster
except ModuleNotFoundError:
    from scripts import asset_studio_grid as grid
    from scripts import asset_studio_raster as raster


def dominant(codes):
    return Counter(codes).most_common(1)[0][0]


def crown(top, cx, cz, width, faceted=False):
    """Pool repeated annular decoration without smearing the cardinal clasps."""
    samples = defaultdict(list)

    def key(x, z):
        x, z = abs(x + 0.5 - cx), abs(z + 0.5 - cz)
        span = max(x, z, (x + z)/math.sqrt(2)) if faceted else math.hypot(x, z)
        return int(span), min(width, int(min(x, z)))

    for z, row in enumerate(top):
        for x, code in enumerate(row):
            if code:
                samples[key(x, z)].append(code)
    fitted = {k: dominant(values) for k, values in samples.items()}
    return lambda x, z: fitted[key(x, z)]


# Three material strips share a fixed sheet, independent of geometry resolution.
# The large panel is for long vertical runs. The other two fit drums and linings.
PATCHES = ((64, 52, 480, 920), (640, 52, 832, 416), (640, 556, 832, 416))


def guide():
    rows = [bytearray(grid.KEY * 1536) for _ in range(1024)]
    for i, (x, y, w, h) in enumerate(PATCHES):
        pitch = 20 if i == 0 else 26
        for v in range(h):
            rows[y + v][3 * x : 3 * (x + w)] = bytes(
                168 if v % pitch == 0 or u % pitch == 0 else 225 for u in range(w) for _ in range(3)
            )
    return grid.png(rows, 1536, 1024)


def pigment(rgb):
    r, g, b = rgb
    if g > 145 and b > 155 and b - r > 48:
        return raster.DISPLAY
    if g - r > 18 and b - r > 25:
        return raster.SMOKED
    if r - g > 55 and r - b > 80:
        return raster.ENAMEL if r > 194 and g < 95 else raster.COPPER
    if r >= 160 and g >= 130 and r - b > 14:
        return raster.IVORY
    return raster.material(rgb)


def read_strips(path, read_rgb, team_rgb=None):
    if team_rgb is not None and (not isinstance(team_rgb, list) or len(team_rgb) != 3
                                 or any(type(c) is not int or not 0 <= c <= 255 for c in team_rgb)
                                 or grid.keyed(team_rgb)):
        raise ValueError('team_rgb must be a non-background RGB swatch')
    dimensions = grid.check_canvas(path, 3, 2)
    px = read_rgb(path, 1536, 1024, native_size=dimensions)
    strips = []
    for i, (x, y, w, h) in enumerate(PATCHES):
        # Check both missing artwork and registration in a surrounding gutter.
        shared = union = 0
        for v in range(-24, h + 24, 4):
            for u in range(-24, w + 24, 4):
                target = 0 <= u < w and 0 <= v < h
                hit = not grid.keyed(px[(y + v) * 1536 + x + u])
                union += hit or target
                shared += hit and target
        if shared < 0.95 * union:
            raise ValueError(f"trim {i + 1} overlaps only {shared / union:.1%}")

        def sample(u, v, x=x, y=y):
            rgb = px[(y + v) * 1536 + x + u]
            if grid.keyed(rgb):
                return 0
            if team_rgb is not None and all(abs(x-y) <= 15 for x, y in zip(rgb, team_rgb)):
                return 1
            return pigment(rgb)

        strips.append([[sample(u, v) for u in range(w)] for v in range(h)])
    return strips


def texture(strip, u, v):
    h, w = len(strip), len(strip[0])
    x, y = int(w * u) % w, min(h - 1, max(0, int(h * v)))
    samples = [strip[min(h - 1, max(0, y + j))][(x + i) % w] for i in (-3, 0, 3) for j in (-3, 0, 3)]
    return dominant([s for s in samples if s] or [raster.SLATE])


def continuous_lights(strip, height):
    """Project thin, uninterrupted luminous rails into the closest voxel row."""
    bands = []
    for y, row in enumerate(strip):
        if row.count(raster.DISPLAY) < len(row) * 0.85:
            continue
        if not bands or bands[-1][-1] + 1 != y:
            bands.append([])
        bands[-1].append(y)
    return {int((sum(band) / len(band) + 0.5) * height / len(strip)) for band in bands}


def coat(solid, size, views, rules, strips):
    result, marks = {}, {}
    if not isinstance(rules, list) or not 1 <= len(rules) <= 16:
        raise ValueError("wrap needs 1..16 bands")
    # Use the uncut shell so a room or a newly exposed deck cannot become facade.
    skin = {p for p in solid if any(raster.shift(p, d) not in solid for d in raster.INWARD)}
    for rule in rules:
        coat_band(solid, skin, size, views, strips, rule, result, marks)
    return result, marks


def box_turn(x, z):
    """Turns along a unit square. Each wall gets equal UV space with
    constant scale on its flat span. Corner samples meet exactly.
    """
    if abs(x) >= abs(z):
        return z / (8*x) + (0.5 if x < 0 else 0) if x else 0.0
    return (0.25 if z > 0 else -0.25) - x / (8*z)


def coat_band(solid, skin, size, views, strips, rule, result, marks):
    nx, ny, nz = size
    if set(rule) - {"min", "max", "repeat", "panel", "inside", "radius", "crown", "phase", "micro", "projection"}:
        raise ValueError("unknown wrap option")
    x0, y0, z0 = rule["min"]
    x1, y1, z1 = rule["max"]
    count = rule["repeat"]
    panel, inside = rule["panel"], rule.get("inside")
    phase = rule.get("phase", 0)
    projection = rule.get("projection", "radial")
    if projection not in ("radial", "box"):
        raise ValueError("choose radial or box for wrap projection")
    if (
        any(type(n) is not int for n in (x0, y0, z0, x1, y1, z1, count, panel))
        or not (
            0 <= x0 < x1 <= nx
            and 0 <= y0 < y1 <= ny
            and 0 <= z0 < z1 <= nz
            and 1 <= count <= 32
            and 0 <= panel <= 2
        )
        or type(phase) not in (int, float)
        or not 0 <= phase <= 1
        or type(rule.get("micro", True)) is not bool
    ):
        raise ValueError("invalid wrap bounds, panel, phase or repeats")
    cx, cz = (x0 + x1) / 2, (z0 + z1) / 2
    radius = rule.get("radius", 0)
    if (
        type(radius) is not int
        or not 0 <= radius <= min(x1 - x0, z1 - z0) / 2
        or bool(radius) != (inside is not None)
        or (inside is not None and (type(inside) is not int or not 0 <= inside <= 2))
    ):
        raise ValueError("lining needs an inner radius and a strip index")
    width = rule.get("crown")
    if width is not None and (type(width) is not int or not 0 <= width <= 32):
        raise ValueError("expected crown clasp half width in cells")
    cap = crown(views[2], cx, cz, width, projection == "box") if width is not None else None

    rails = continuous_lights(strips[inside], y1 - y0) if inside is not None else set()

    def sample(x, y, z, strip):
        dx, dz = (x-cx)/(x1-x0), (z-cz)/(z1-z0)
        u = box_turn(dx, dz) * count if projection == "box" else math.atan2(dz, dx) * count / math.tau
        return texture(strip, (u + 0.5 + phase) % 1, (y1 - y) / (y1 - y0))

    for p in skin:
        x, y, z = p
        if not (x0 <= x < x1 and y0 <= y < y1 and z0 <= z < z1):
            continue
        if p in result:
            raise ValueError("wrap regions overlap")
        dx, dz = x + 0.5 - cx, z + 0.5 - cz
        if cap and (x, y + 1, z) not in solid and views[2][z][x]:
            result[p] = cap(x, z)
            continue
        is_inner = math.hypot(dx, dz) < radius
        if is_inner and y1 - 1 - y in rails:
            result[p] = raster.DISPLAY
            continue
        strip = strips[inside if is_inner else panel]
        result[p] = sample(x + 0.5, y + 0.5, z + 0.5, strip)
        if not rule.get("micro", True):
            continue
        # One detail face per cell. Prefer the least oblique exposed axis.
        faces = (0, 3, 1, 4) if abs(dx) >= abs(dz) else (1, 4, 0, 3)
        for i in faces:
            if raster.shift(p, raster.INWARD[i], -1) in solid:
                continue
            codes = tuple(
                sample(x + (0.5 if i % 3 == 0 else u), y + v, z + (u if i % 3 == 0 else 0.5), strip)
                for v in (0.75, 0.25)
                for u in (0.25, 0.75)
            )
            if len(set(codes)) > 1:
                marks[p] = raster.FACE[i], codes
            break
