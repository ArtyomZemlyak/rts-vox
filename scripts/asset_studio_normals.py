"""Convert camera-space normal maps into conservative voxel bevels."""

from statistics import median

try:
    import asset_studio_grid as grid
except ModuleNotFoundError:
    from scripts import asset_studio_grid as grid


def read_normals(path, size, read_rgb, shell):
    """Sample in sheet coordinates. Key only saturated pink, not rightward normals."""
    dimensions = grid.check_canvas(path, 3, 2)
    edge = next(grid.frames(size))[0]
    if dimensions[0] < 9 * (max(size) + 10):
        raise ValueError("normal map needs at least three samples per voxel")
    stride = 3 * edge
    pixels = read_rgb(path, stride, 2 * edge, native_size=dimensions)
    panels, scores = [], []
    for i, (_, pitch, x, y, w, h) in enumerate(grid.frames(size)):
        panel = {}
        union = common = bad = 0
        for v in range(-4, h + 4):
            for u in range(-4, w + 4):
                a, b = grid.orient(i, w, h, u, v)
                expected = 0 <= a < w and 0 <= b < h and shell[i][b][a] >= 0
                samples = []
                for dv in (1, 3, 5):
                    row = (y + pitch*v + dv*pitch//6)*stride
                    for du in (1, 3, 5):
                        r, g, blue = pixels[row + x + pitch*u + du*pitch//6]
                        if min(r, blue) > 205 and g < 65:
                            continue
                        samples.append((r, g, blue))
                hit = len(samples) >= 5
                union += hit or expected
                if not hit or not expected:
                    continue
                common += 1
                r, g, blue = map(median, zip(*samples))
                dx, dy, z = r - 128, 128 - g, blue - 128
                if z < 40 or not 78**2 <= dx*dx + dy*dy + z*z <= 164**2:
                    bad += 1
                    continue
                # Positive gradient means deeper into the model. Flip the
                # vector as well as coordinates on the three reversed views.
                panel[a, b] = ((-dx if i in (3, 4) else dx)/z,
                               (-dy if i == 5 else dy)/z)
        if not common or common * 100 < union * 92:
            raise ValueError(f"{path.name}: normal panel {i+1} overlaps only "
                             f"{common/max(1, union):.1%}, regenerate on the grid")
        if bad * 10 > common:
            raise ValueError(f"{path.name}: panel {i+1} is not a camera-space normal map")
        scores.append((common, union))
        panels.append(panel)
    return panels, scores


def bevels(depth, shell, panels, skip=()):
    """Integrate short coherent ramps on flush, coplanar portions of the hull."""
    changed = []
    for side, vectors in enumerate(panels):
        face, base = depth[side], shell[side]
        proposals = {}
        if side != 5 and side not in skip:
            for (u, v), slope in vectors.items():
                if face[v][u] != 1:
                    continue
                axis = int(abs(slope[1]) > abs(slope[0]))
                gradient = slope[axis]
                if abs(gradient) < 0.35:
                    continue
                direction = 1 if gradient > 0 else -1
                du, dv = (0, direction) if axis else (direction, 0)
                # Isolated dots and painted seams are too small for geometry.
                # Require agreement across the width of the strip.
                if not any(vectors.get((u + k*dv, v + k*du), (0, 0))[axis]*direction >= 0.30
                           for k in (-1, 1)):
                    continue
                distance = min(1, abs(gradient)) / 2
                for n in (1, 2, 3, 4):
                    p, q = u - n*du, v - n*dv
                    s = vectors.get((p, q), (0, 0))[axis]*direction
                    if s < 0.30 or face[q][p] != 1 or base[q][p] != base[v][u]:
                        break
                    distance += min(1, s)
                if distance >= 0.75:
                    proposals[u, v] = 1 + min(2, int(distance+0.5))
        for (u, v), level in proposals.items():
            face[v][u] = level
        changed.append(set(proposals))
    return changed
