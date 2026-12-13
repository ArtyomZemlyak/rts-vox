"""Generate and read fixed-pitch orthographic sheets in voxel coordinates."""
import struct
import zlib

try:
    import asset_studio_raster as raster
except ModuleNotFoundError:
    from scripts import asset_studio_raster as raster


KEY = (255, 0, 255)
PALETTE = dict(raster.PALETTE)
FINISH_RGB = (
    (0, 0, 0), (33, 108, 136), (45, 52, 60), (112, 228, 251), (24, 30, 38),
    (240, 177, 73), (147, 158, 168), (41, 205, 186), (220, 216, 198), (241, 122, 34),
    (159, 78, 40), (36, 72, 84), (99, 231, 247), (185, 192, 198), (61, 79, 97),
)


def pigment(rgb):
    r, g, b = rgb
    if b-r > 23 and g-r > 18:
        return raster.DISPLAY if g >= 164 and b >= 180 else 1  # team paint
    return raster.material(rgb)


def frames(size):
    nx, ny, nz = size
    span = max(size) + 10
    pitch = min(16, 720 // span)
    edge = span * pitch
    for i, (w, h) in enumerate(((nz, ny), (nx, ny), (nx, nz)) * 2):
        x = (i % 3) * edge + (edge - pitch*w) // 2
        y = (i // 3) * edge + (edge - pitch*h) // 2
        yield edge, pitch, x, y, w, h


def project_shell(size, views, *, solid=None):
    """Use one occupancy for all views. The second row faces away from the first."""
    nx, ny, nz = size
    if solid is None:
        solid = raster.hull(size, views)
    depths = [[[-1]*w for _ in range(h)] for _, _, _, _, w, h in frames(size)]
    for x, y, z in solid:
        for i, (u, v) in enumerate(raster.project(x, y, z, ny)*2):
            depth = (x, nz-1-z, y, nx-1-x, z, ny-1-y)[i]
            row = depths[i][v]
            row[u] = max(row[u], depth)
    return depths


def orient(i, w, h, u, v):
    if i in (3, 4):
        return w-1-u, v
    return (u, h-1-v) if i == 5 else (u, v)


def png(rows, width, height):
    def chunk(tag, data):
        return (struct.pack(">I", len(data)) + tag + data
                + struct.pack(">I", zlib.crc32(tag+data)))

    header = struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0)
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header)
            + chunk(b"IDAT", zlib.compress(b"".join(b"\0"+row for row in rows)))
            + chunk(b"IEND", b""))


def guide(size, views=None, *, shell=None, palette=PALETTE):
    """Export a coordinate template, with grid lines only inside the silhouette."""
    depth = shell if shell is not None else (project_shell(size, views) if views else None)
    edge = next(frames(size))[0]
    rows = [bytearray(KEY * (3*edge)) for _ in range(2*edge)]
    for i, (_, pitch, x, y, w, h) in enumerate(frames(size)):
        for v in range(h):
            for u in range(w):
                a, b = orient(i, w, h, u, v)
                if depth and depth[i][b][a] < 0:
                    continue
                rgb = (206, 214, 219)
                if depth:
                    d = depth[i][b][a]
                    if shell is not None:
                        rgb = palette[views[i][b][a]]
                    else:
                        rgb = PALETTE[views[i % 3][b][a]] if i < 3 or i == 4 else (146, 157, 169)
                    # Depth contours help the artist separate coplanar areas and steps.
                    rgb = tuple(max(12, c - min(45, (size[(0, 2, 1)[i%3]]-1-d)*2)) for c in rgb)
                start = 3*(x+pitch*u)
                dim = bytes(c*4//5 for c in rgb)
                line = dim + bytes(rgb)*(pitch-1)
                for k in range(pitch):
                    rows[y+pitch*v+k][start:start+3*pitch] = line if k else dim*pitch
    return png(rows, 3*edge, 2*edge)


def keyed(rgb):
    r, g, b = rgb
    return min(r, b) - g > 55 and abs(r-b) < 70


def check_canvas(path, columns, rows):
    with path.open("rb") as file:
        header = file.read(24)
    if not header.startswith(b"\x89PNG\r\n\x1a\n") or len(header) != 24:
        raise ValueError(f"{path.name}: use a PNG grid atlas")
    width, height = struct.unpack(">II", header[16:])
    if not width or not height or abs(rows*width - columns*height) > max(2, height//100):
        raise ValueError(f"{path.name}: grid canvas must be {columns}:{rows}")
    return width, height


def depth_code(rgb):
    # Zero is reserved for the chroma key. White is flush, black is
    # recessed three cells. Colour artwork is not a depth mask.
    if max(rgb) - min(rgb) > 48:
        return 5
    return 4 - (sum(rgb) + 127) // 255


def read_atlas(path, size, read_rgb, base=None, *, depth=False, shell=None, classify=raster.material):
    """Sample a single shared canvas. Never fit a separate box to each view."""
    dimensions = check_canvas(path, 3, 2)
    depths = shell if shell is not None else (project_shell(size, base) if base else None)
    edge = next(frames(size))[0]
    stride = 3*edge
    pixels = (read_rgb(path, stride, 2*edge, native_size=dimensions) if shell is not None
              else read_rgb(path, stride, 2*edge))

    def pixel(x, y):
        return pixels[y*stride+x]

    panels, tiles, scores = [], [], []
    for i, (_, pitch, x, y, w, h) in enumerate(frames(size)):
        # Include the gutter in the measurement, so rescaling or shifting
        # a panel can't get a perfect score by overflowing its target box.
        sub = None if depth else {}
        margin = 4
        bounds = (x-margin*pitch, y-margin*pitch, (w+2*margin)*pitch, (h+2*margin)*pitch)
        grid = raster.sample_grid(pixel, keyed, bounds, (w+2*margin, h+2*margin),
                                  depth_code if depth else classify, sub)
        hits = {(u-margin, v-margin) for v, row in enumerate(grid)
                for u, c in enumerate(row) if c}
        if not hits:
            raise ValueError(f"{path.name}: empty grid panel {i+1}")
        if depth and sum(row.count(5) for row in grid) > len(hits)//50:
            raise ValueError(f"{path.name}: depth panel {i+1} must be grayscale")
        if depths:
            expected = {orient(i, w, h, a, b) for b, row in enumerate(depths[i])
                        for a, d in enumerate(row) if d >= 0}
            common, union = len(expected & hits), len(expected | hits)
            scores.append([common, union])
            if common*100 < 92*union:
                raise ValueError(f"{path.name}: grid panel {i+1} overlaps only "
                                 f"{common/union:.1%}, regenerate on the guide (minimum 92%)")
        else:
            expected = hits
            if any(not (0 <= u < w and 0 <= v < h) for u, v in hits):
                raise ValueError(f"{path.name}: silhouette outside grid in panel {i+1}")

        valid = hits & expected
        panel = [[0]*w for _ in range(h)]
        detail = {}
        for u, v in sorted(expected):
            a, b = u+margin, v+margin
            if (u, v) in hits:
                panel[v][u] = grid[b][a] if grid[b][a] != 5 else 1
                if sub and (a, b) in sub:
                    detail[u, v] = sub[a, b]
            elif depth:
                panel[v][u] = 1
            else:
                # The generator sometimes rounds a stepped corner. Extend
                # only the base finish, never a decal, into those cells.
                near = [grid[b+dy][a+dx] for dy, dx in ((0, -1), (0, 1), (-1, 0), (1, 0))
                        if (u+dx, v+dy) in valid]
                p, q = orient(i, w, h, u, v)
                panel[v][u] = near[0] if near else base[i if shell is not None and len(base) == 6 else i % 3][q][p]
        panels.append(panel)
        tiles.append(detail)
    return panels[:3], panels[3:], tiles, scores


def blueprint(path, size, read_rgb):
    """Retain the cell coordinates of a new six-view blockout between art passes."""
    views, reverse, _, _ = read_atlas(path, size, read_rgb)
    raster.register_reverse(views, reverse)
    palette = {0: 0, raster.IVORY: 8, raster.ALLOY: 8, raster.STEEL: 6,
               raster.SLATE: 6, raster.SMOKED: 7, raster.DISPLAY: 7}
    return [[[palette.get(c, 4) for c in row] for row in panel] for panel in views]

DECK_EDGE = 640


def deck_frame(panel, dims):
    w, h = dims
    pitch = min(16, DECK_EDGE // (max(w, h)+8))
    x = panel % 2 * DECK_EDGE + (DECK_EDGE - pitch*w)//2
    y = panel // 2 * DECK_EDGE + (DECK_EDGE - pitch*h)//2
    return x, y, pitch


def deck_guide(panels):
    edge = 2*DECK_EDGE
    rows = [bytearray(KEY * edge) for _ in range(edge)]
    for i, (w, h) in panels.items():
        x, y, pitch = deck_frame(i, (w, h))
        for v in range(h):
            for u in range(w):
                wall = u in (0, w-1) or v in (0, h-1)
                start = 3*(x+pitch*u)
                dim, fill = (205, 255) if wall else (52, 16)
                for k in range(pitch):
                    line = [dim]+[fill]*(pitch-1) if k else [dim]*pitch
                    rows[y+pitch*v+k][start:start+3*pitch] = bytes(c for c in line for _ in range(3))
    return png(rows, edge, edge)


def read_deck(pixels, panel, dims):
    x, y, pitch = deck_frame(panel, dims)
    w, h = dims

    def pixel(a, b):
        return pixels[b*DECK_EDGE*2+a]

    plan = raster.sample_grid(pixel, keyed, (x, y, w*pitch, h*pitch), dims, raster.deck_code, None)
    if sum(not c for row in plan for c in row)*100 > 5*w*h:
        raise ValueError(f"deck {panel+1} is misaligned with its grid")
    return raster.validate_deck(plan)
