"""Apply generated materials and section plans while locking a supplied voxel exterior."""

from collections import deque
from math import prod

if __package__:
    from . import asset_studio_image_sections as sections
    from . import asset_studio_image_unit as image
    from . import asset_studio_raster as raster
else:
    import asset_studio_image_sections as sections
    import asset_studio_image_unit as image
    import asset_studio_raster as raster

paint = image.paint


def occupancy(size, cells):
    nx, ny, nz = size
    data = bytearray(prod(size))
    for x, y, z in cells:
        if not (0 <= x < nx and 0 <= y < ny and 0 <= z < nz):
            raise ValueError("outside supplied grid")
        data[x + nx * (y + ny * z)] = 1
    return bytes(data)


def skin_of(size, cells):
    mask = occupancy(size, cells)
    return sections._exterior_shell_mask(
        *size, mask, sections._exterior_air_mask(*size, mask)
    )


def register(panel, mask, width, height, target):
    """Fill small contour differences from adjacent observations, never grow a part."""
    area = width * height
    if (
        min(width, height) <= 0
        or len(panel) != 12 * area
        or len(mask) != area
        or len(target) != area
        or not any(target)
    ):
        raise ValueError("invalid registration grid")
    overlap = sum(x & y for x, y in zip(mask, target))
    iou = overlap / (sum(mask) + sum(target) - overlap)
    if iou < 0.80:
        raise ValueError(f"material guide deviates from geometry ({iou:.1%} overlap)")
    root = [i if v else -1 for i, v in enumerate(mask)]
    queue = deque(i for i, v in enumerate(mask) if v)
    while queue:
        i = queue.popleft()
        for j in (i - width, i + width, i - 1, i + 1):
            if (
                0 <= j < len(mask)
                and (i // width == j // width or i % width == j % width)
                and root[j] < 0
            ):
                root[j] = root[i]
                queue.append(j)
    data = bytearray(paint.clean_panel(panel, 2 * width, mask))
    for i, v in enumerate(target):
        if not v or mask[i]:
            continue
        j = root[i]
        for offset in (0, 6 * width):
            a = 6 * (i % width + 2 * width * (i // width)) + offset
            b = 6 * (j % width + 2 * width * (j // width)) + offset
            data[a : a + 6] = data[b : b + 6]
    return bytes(data), iou


def register_contours(panel, mask, width, height, target):
    """Align corresponding runs when an independent artist drew the stock.

    Preserve samples at shared coordinates where the number of openings
    differs. Only stretch runs with matching order and nearby endpoints.
    Ordinary locked transfers continue to require unwarped masks.
    """
    overlap = sum(x & y for x, y in zip(mask, target))
    if (
        min(width, height) <= 0
        or len(mask) != width * height
        or len(target) != len(mask)
        or len(panel) != 12 * len(mask)
    ):
        raise ValueError("invalid registration grid")
    area = sum(mask) + sum(target) - overlap
    if not area or overlap / area < 0.65:
        raise ValueError("unrelated material and stock contours")
    raw = paint.clean_panel(panel, 2 * width, mask)
    result = bytearray(raw)
    coverage = bytearray(mask)

    def runs(row):
        start = None
        for x, hit in enumerate([*row, 0]):
            if hit and start is None:
                start = x
            elif not hit and start is not None:
                yield start, x
                start = None

    def band(data, y):
        return list(runs(data[y * width : (y + 1) * width]))

    source = [band(mask, y) for y in range(height)]
    for y in range(height):
        dst = band(target, y)
        if not dst:
            continue

        def error(j, dst=dst, y=y):
            if len(source[j]) != len(dst):
                return float("inf")
            return 2 * abs(j - y) + max(
                abs(a - c) + abs(b - d) for (a, b), (c, d) in zip(source[j], dst)
            )

        j = min(
            range(max(0, y - height // 9), min(height, y + height // 9 + 1)), key=error
        )
        if error(j) > width * 0.34:
            continue
        # Both masks for this scanline are now expressed in stock coordinates.
        coverage[y * width : (y + 1) * width] = bytes(
            target[y * width : (y + 1) * width]
        )
        for (a, b), (c, d) in zip(source[j], dst):
            for u in range(2 * (d - c)):
                v = min(2 * (b - a) - 1, (2 * u + 1) * (b - a) // (2 * (d - c)))
                for t in (0, 1):
                    sp = 3 * ((2 * j + t) * 2 * width + 2 * a + v)
                    dp = 3 * ((2 * y + t) * 2 * width + 2 * c + u)
                    result[dp : dp + 3] = raw[sp : sp + 3]
    return register(result, coverage, width, height, target)


def transfer(
    size,
    cells,
    cuts,
    sheet,
    plans,
    read_rgb,
    core=2,
    *,
    mobile=True,
    fit=False,
    bearings=(),
):
    """Only coordinates and shape codes enter from the author. All art is registered."""
    nx, ny, nz = size
    cells = set(cells)
    hull = occupancy(size, cells)
    skin = skin_of(size, cells)
    _, masks, raw, _ = image.read_sheet(sheet, read_rgb, register=size)
    dims = ((nz, ny), (nx, ny), (nx, nz))
    target = [bytearray(w * h) for w, h in dims]
    for x, y, z in cells:
        for i, (u, v) in enumerate(raster.project(x, y, z, ny)):
            target[i][u + v * dims[i][0]] = 1
    match = paint.matcher(image.PALETTE)
    colors, scores, codes = {}, {}, []
    for key, (w, h), valid in zip(image.VIEWS, dims, target):
        mapper = register_contours if fit else register
        colors[key], scores[key] = mapper(raw[key], masks[key], w, h, valid)
        codes.append(image.appearance(colors[key], w, h, match))
    cross = image.appearance(raw["section"], nx, ny, match)
    # All simulation roles are assigned on the original intact stock.
    finishes = {}
    for x, y, z in cells:
        i = x + nx * (y + ny * z)
        side = codes[1][x + nx * (ny - 1 - y)]
        material = side if skin[i] else cross[x + nx * (ny - 1 - y)]
        finishes[x, y, z] = material or side or raster.STEEL
    for p, (_, _, i, u, v) in raster.surface_map(cells, ny, 5).items():
        finishes[p] = codes[i % 3][v * dims[i % 3][0] + u] or finishes[p]
    volume, fuel = raster.encode_body(size, cells, finishes, core, mobile)
    stock = bytes(((c & 15) - 1) * 16 + (c >> 4) if c else 0 for c in volume)
    tiles, _ = paint.bake(size, stock, colors, image.PALETTE)
    volume, micro = image.fit_tiles(tiles, volume, size)

    # Guard the original exterior, roles and ramp backing across BOTH carving passes.
    protected = bytearray(skin)
    for i, occupied in enumerate(occupancy(size, bearings)):
        if occupied:
            protected[i] = 1
    for i, c in enumerate(volume):
        if c and (c & 15) != raster.ARMOUR:
            protected[i] = 1
    raster.protect_shapes(size, hull, cuts, protected)
    # Give the first carving pass the protected cells before it searches for
    # bridges. Restoring an isolated pin afterwards can strand its whole core.
    filled, _ = sections.carve(size, hull, masks["section"], protected=protected)
    volume = bytes(c if filled[i] else 0 for i, c in enumerate(volume))
    longitudinal = sum(hull) - sum(map(bool, volume))
    air = []
    layers, _ = image.read_layers(plans, read_rgb, size, masks["top"], air=air)
    volume, voids = image.carve_plans(size, volume, air, protected, cuts=cuts)
    volume, painted = image.apply_layers(size, volume, layers, skin)
    if any(protected[i] and not v for i, v in enumerate(volume)):
        raise ValueError("lost exterior or role")
    return (
        volume,
        fuel,
        micro,
        {
            "overlap": scores,
            "longitudinal": longitudinal,
            "plan_voids": voids["removed"],
            "painted": painted,
        },
    )
