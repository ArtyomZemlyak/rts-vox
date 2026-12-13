"""Compile generated XZ sections into a registered 3D shell, including hidden air."""

import math

try:
    import asset_studio_grid as grid
    import asset_studio_raster as raster
except ModuleNotFoundError:
    from scripts import asset_studio_grid as grid
    from scripts import asset_studio_raster as raster


def frame(size):
    nx, _, nz = size
    pitch = min(16, 720 // (max(nx, nz) + 10))
    edge = (max(nx, nz) + 10) * pitch
    return edge, pitch, (edge - nx * pitch) // 2, (edge - nz * pitch) // 2


def components(mask):
    """Split footprints using the same edge contacts used by the volume."""
    pending = set(mask)
    while pending:
        stack = [pending.pop()]
        found = set(stack)
        while stack:
            x, z = stack.pop()
            for q in ((x+1, z), (x-1, z), (x, z+1), (x, z-1)):
                if q in pending:
                    pending.remove(q)
                    found.add(q)
                    stack.append(q)
        yield found


def closes_notch(part, added, envelope):
    # A missing corner is open on both axes. A slot has material on
    # opposite sides. Respect even a one-cell slot in an authored envelope.
    # After image registration, allow one cell of outline jitter and fill
    # material explicitly requested in the envelope.
    for a, b in ((0, 1), (1, 0)):
        rows = {}
        for point in part:
            rows.setdefault(point[a], []).append(point[b])
        spans = {k: (min(row), max(row)) for k, row in rows.items()}
        blocked = {p for p in added if spans[p[a]][0] < p[b] < spans[p[a]][1]}
        if envelope is None:
            if blocked:
                return True
        else:
            for gap in components(blocked - envelope):
                if len({p[a] for p in gap}) > 1:
                    return True
    return False


def fit_facets(mask, envelope=None):
    """Find four integer corner cuts minimizing changed area per component.
    The half-span bound keeps the corner triangles disjoint. Preserve enclosed
    holes exactly and reject a fit that closes an open notch or joins piers.
    """
    parts = list(components(mask))
    fitted = set()
    for part in parts:
        x0, x1 = min(x for x, _ in part), max(x for x, _ in part)
        z0, z1 = min(z for _, z in part), max(z for _, z in part)
        limit = min(x1-x0+1, z1-z0+1)//2
        box = {(x, z) for x in range(x0, x1+1) for z in range(z0, z1+1)}
        holes = set()
        for gap in components(box - part):
            if all(x0 < x < x1 and z0 < z < z1 for x, z in gap):
                holes.update(gap)
        plate = box - holes
        for ox, sx in ((x0, 1), (x1, -1)):
            for oz, sz in ((z0, 1), (z1, -1)):
                saved = best = depth = 0
                for d in range(limit):
                    for u in range(d+1):
                        cell = ox+sx*u, oz+sz*(d-u)
                        if cell in plate:
                            saved += -1 if cell in part else 1
                    if saved > best:
                        best, depth = saved, d+1
                for d in range(depth):
                    for u in range(d+1):
                        plate.discard((ox+sx*u, oz+sz*(d-u)))
        outer = plate | holes
        if any((x+dx, z+dz) not in outer for x, z in holes
               for dx, dz in ((1, 0), (-1, 0), (0, 1), (0, -1))):
            raise ValueError("facet cut would open a protected hole")
        if not plate or len(plate ^ part) > 0.12 * len(part):
            raise ValueError("facet fit changed over 12% of a footprint, split it into simpler profiles")
        if closes_notch(part, plate - part, envelope):
            raise ValueError("facet fit would close a notch, keep this profile unfitted")
        fitted.update(plate)
    if sum(1 for _ in components(fitted)) != len(parts):
        raise ValueError("facet fit changed the number of supports")
    return fitted


def envelopes(size, spec):
    nx, _, nz = size
    profiles = spec["profiles"]
    if not 1 <= len(profiles) <= 6:
        raise ValueError("use one to six section profiles")
    masks = []
    for profile in profiles:
        if set(profile) - {"boxes", "ring", "smooth", "facets"}:
            raise ValueError("expected boxes or a ring for a section envelope")
        if type(profile.get("facets", False)) is not bool or (
                profile.get("facets") and profile.get("smooth")):
            raise ValueError("choose either facets or smoothing, not both")
        cells = set()
        for x0, z0, x1, z1 in profile.get("boxes", []):
            if not (0 <= x0 < x1 <= nx and 0 <= z0 < z1 <= nz):
                raise ValueError("section box outside the grid")
            cells.update((x, z) for x in range(x0, x1) for z in range(z0, z1))
        if "ring" in profile:
            inner, outer = profile["ring"]
            if not 0 <= inner < outer <= min(nx, nz) / 2:
                raise ValueError("invalid ring radii")
            cells.update(
                (x, z)
                for z in range(nz)
                for x in range(nx)
                if inner <= math.hypot(x + 0.5 - nx / 2, z + 0.5 - nz / 2) < outer
            )
        if not cells:
            raise ValueError("empty section envelope")
        masks.append(fit_facets(cells) if profile.get('facets') else cells)
    return masks


def guide(size, masks):
    edge, pitch, left, top = frame(size)
    rows = [bytearray(grid.KEY * (3 * edge)) for _ in range(2 * edge)]
    for i, mask in enumerate(masks):
        for x, z in mask:
            start = 3 * ((i % 3) * edge + left + x * pitch)
            y = (i // 3) * edge + top + z * pitch
            for k in range(pitch):
                rows[y + k][start : start + 3 * pitch] = b"\xff" * (3 * pitch)
    return grid.png(rows, 3 * edge, 2 * edge)


def fair(mask, nx, nz, radius):
    """Round off sub-grid slivers with a compact, symmetric weighted stencil."""
    weights = [
        (i, j, (radius + 1) ** 2 - i * i - j * j)
        for i in range(-radius, radius + 1)
        for j in range(-radius, radius + 1)
        if i * i + j * j < (radius + 1) ** 2
    ]
    total = sum(w for _, _, w in weights)
    return {
        (x, z)
        for x in range(nx)
        for z in range(nz)
        if 2 * sum(w for dx, dz, w in weights if (x + dx, z + dz) in mask) >= total
    }


def sample(path, size, spec, read_rgb, expected):
    nx, _, nz = size
    edge, pitch, left, top = frame(size)
    dimensions = grid.check_canvas(path, 3, 2)
    if dimensions[0] < (max(nx, nz) + 10) * 9:
        raise ValueError("use at least three pixels per section cell")
    pixels = read_rgb(path, 3 * edge, 2 * edge, native_size=dimensions)
    symmetry = spec.get("symmetry", "")
    if symmetry not in ("", "x", "z", "xz"):
        raise ValueError("invalid section symmetry")
    masks, scores = [], []
    for i, envelope in enumerate(expected):
        hits = {}
        for z in range(-4, nz + 4):
            for x in range(-4, nx + 4):
                x0 = (i % 3) * edge + left + x * pitch
                y0 = (i // 3) * edge + top + z * pitch
                votes = 0
                for a in (1, 3, 5):
                    for b in (1, 3, 5):
                        rgb = pixels[(y0 + a * pitch // 6) * 3 * edge + x0 + b * pitch // 6]
                        if min(rgb) > 160:
                            votes += 1
                        elif not grid.keyed(rgb) and (max(rgb) < 160 or min(rgb[::2]) < 160):
                            raise ValueError(f"section {i + 1} must be white on magenta")
                hits[x, z] = votes
        raw = {p for p, n in hits.items() if n >= 5}
        score = len(raw & envelope) / len(raw | envelope)

        # Recenter small translation errors only. Never stretch a footprint.
        def offset(axis, envelope=envelope, raw=raw):
            center = lambda cells: sum(p[axis] for p in cells) / len(cells)
            return round(center(envelope) - center(raw))

        if score < 0.70:
            raise ValueError(f"section {i + 1} overlap too low ({score:.1%})")
        dx, dz = offset(0), offset(1)
        if max(abs(dx), abs(dz)) > 2:
            raise ValueError(f"section {i + 1} moved too far")
        hits = {(x + dx, z + dz): n for (x, z), n in hits.items()}
        raw = {(x + dx, z + dz) for x, z in raw}
        if any(not (0 <= x < nx and 0 <= z < nz) for x, z in raw):
            raise ValueError(f"section {i + 1} outside layout after registration")
        mask = set()
        for x in range(nx):
            for z in range(nz):
                xs = (x, nx - 1 - x) if "x" in symmetry else (x,)
                zs = (z, nz - 1 - z) if "z" in symmetry else (z,)
                votes = sum(hits[u, v] for u in xs for v in zs)
                threshold = len(xs) * len(zs) * 9
                if 2 * votes > threshold or (2 * votes == threshold and (x, z) in envelope):
                    mask.add((x, z))
        if not mask or len(raw ^ mask) > 0.20 * len(raw):
            raise ValueError(f"section {i + 1} conflicts with requested symmetry")
        radius = spec["profiles"][i].get("smooth", 0)
        if type(radius) is not int or not 0 <= radius <= 4:
            raise ValueError("smooth must be a radius of 0..4 cells")
        if radius:
            mask = fair(mask, nx, nz, radius)
            if not mask or len(raw ^ mask) > 0.20 * len(raw):
                raise ValueError(f"smoothing erased features on section {i + 1}")
        before_fit = mask
        if spec["profiles"][i].get("facets"):
            mask = fit_facets(mask, envelope)
            if len(raw ^ mask) > 0.20 * len(raw):
                raise ValueError(f"facet and symmetry edits exceeded 20% on section {i+1}")
        masks.append(mask)
        scores.append(
            {
                "overlap": round(score, 5),
                "raw": len(raw),
                "fitted": len(mask),
                "translation": [dx, dz],
                "adjusted": len(raw ^ mask),
                "facet_edits": len(before_fit ^ mask),
            }
        )
    return masks, scores


def distance(mask, nx, nz):
    """Signed chamfer distance. Zero lies halfway between occupied and empty."""
    field = {}
    for z in range(-1, nz + 1):
        for x in range(-1, nx + 1):
            field[x, z] = (
                5
                if any(
                    ((x + dx, z + dz) in mask) != ((x, z) in mask)
                    for dx, dz in ((1, 0), (-1, 0), (0, 1), (0, -1))
                )
                else 10000
            )
    for direction in (1, -1):
        for x, z in field if direction == 1 else reversed(field):
            field[x, z] = min(
                field[x, z],
                field.get((x - direction, z), 10000) + 10,
                field.get((x, z - direction), 10000) + 10,
                field.get((x - direction, z - direction), 10000) + 14,
                field.get((x + direction, z - direction), 10000) + 14,
            )
    return {p: d if p in mask else -d for p, d in field.items()}


def assemble(size, spec, masks):
    nx, ny, nz = size
    fields = [distance(m, nx, nz) for m in masks]
    solid = set()
    start = 0
    for band in spec["layers"]:
        if (
            len(band) not in (2, 3)
            or any(type(n) is not int for n in band)
            or not start < band[0] <= ny
            or not all(0 <= n < len(masks) for n in band[1:])
        ):
            raise ValueError("expected ascending [end, profile, optional next profile] sections")
        end, a, b = band[0], fields[band[1]], fields[band[-1]]
        for y in range(start, end):
            for x in range(nx):
                for z in range(nz):
                    if (end - y - 1) * a[x, z] + (y - start + 1) * b[x, z] > 0:
                        solid.add((x, y, z))
        start = end
    if start != ny or not solid or min(p[1] for p in solid) != 0:
        raise ValueError("sections must cover the full height and reach the base")
    for box in spec.get("air", []):
        lo, hi = box["min"], box["max"]
        if (
            len(lo) != 3
            or len(hi) != 3
            or not all(
                type(a) is int and type(b) is int and 0 <= a < b <= c for a, b, c in zip(lo, hi, size)
            )
        ):
            raise ValueError("invalid protected void")
        solid.difference_update(
            (x, y, z)
            for x in range(lo[0], hi[0])
            for y in range(lo[1], hi[1])
            for z in range(lo[2], hi[2])
        )
    if not solid or min(p[1] for p in solid) != 0:
        raise ValueError("protected air removed the base")
    if len(raster.connected(solid)) != len(solid):
        raise ValueError("section stack contains detached geometry")
    return solid


def reconstruct(path, size, spec, read_rgb):
    if set(spec) - {"atlas", "profiles", "symmetry", "layers", "air"}:
        raise ValueError("unexpected section key")
    masks, scores = sample(path, size, spec, read_rgb, envelopes(size, spec))
    solid = assemble(size, spec, masks)
    return solid, masks, scores


def project(size, solid):
    depth = grid.project_shell(size, None, solid=solid)
    base = [[[8 if d >= 0 else 0 for d in row] for row in panel] for panel in depth]
    return depth, base
