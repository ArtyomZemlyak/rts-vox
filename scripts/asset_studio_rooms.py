"""Additional measured interior pass. Cyan is free space, white is structure."""

import hashlib
from math import prod

if __package__:
    from . import asset_studio_image_sections as sections
    from . import asset_studio_image_unit as image
    from . import asset_studio_raster as raster
else:
    import asset_studio_image_sections as sections
    import asset_studio_image_unit as image
    import asset_studio_raster as raster


def read_rooms(path, read_rgb, size, top):
    """Sample each plan independently. Unknown colours can never authorize carving."""
    nx, _, nz = size
    edge = image.EDGE
    rgb = read_rgb(path, edge, edge)
    footprint = bytes(not (min(r, b) - g > 85 and min(r, b) > 130) for r, g, b in rgb)
    boxes = image.bounds(footprint, edge)
    cyan = bytes(r <= 60 and min(g, b) >= 190 for r, g, b in rgb)
    white = bytes(min(c) >= 205 for c in rgb)
    masks, registration = [], []
    for key in ("top", "side", "front", "section"):
        box = boxes[key]
        x, y, u, v = box
        ratio = (u - x) * nz / ((v - y) * nx)
        mask, _ = image.sample(rgb, footprint, box, nx, nz)
        common = sum(a & b for a, b in zip(mask, top, strict=True))
        overlap = common / (sum(mask) + sum(top) - common)
        if not 0.75 <= ratio <= 4 / 3 or overlap < 0.90:
            raise ValueError(
                f"{key} room plan does not match roof ({overlap:.1%}, aspect {ratio:.2f})"
            )
        pixels = [
            i
            for j in range(y, v)
            for i in range(j * edge + x, j * edge + u)
            if footprint[i]
        ]
        if sum(white[i] + cyan[i] for i in pixels) < 0.91 * len(pixels) or sum(
            white[i] for i in pixels
        ) < 0.08 * len(pixels):
            raise ValueError("room plan needs white structure and cyan air on magenta")
        _, samples = image.sample(rgb, cyan, box, nx, nz)
        # A vote is a majority within one of four separately sampled quadrants.
        # Require three votes to preserve fine white pillars and seams.
        cells = bytearray(nx * nz)
        for i, hit in enumerate(mask):
            row, col = divmod(i, nx)
            start = (2 * row * nx + col) * 6
            votes = sum(
                samples[start + offset] != 255 for offset in (0, 3, nx * 6, nx * 6 + 3)
            )
            cells[i] = hit and top[i] and votes >= 3
        if sum(cells) < 4:
            raise ValueError("room plan lacks clear cyan evidence")
        masks.append(bytes(cells))
        registration.append({"iou": round(overlap, 4), "cyan": sum(cells)})
    if len(set(masks)) != 4:
        raise ValueError("room sheet needs four distinct levels")
    return masks, registration


def measure(size, volume, exterior=None):
    """Count sealed air, connected regions, and centres of full 3³ and 5³ empty cubes."""
    nx, ny, _nz = size
    if exterior is None:
        exterior = sections._exterior_air_mask(*size, volume)
    air = bytearray(not c and not e for c, e in zip(volume, exterior, strict=True))
    _, groups = sections._label_components(*size, air)
    count = sum(air)
    stats = {
        "closed": count,
        "regions": len(groups),
        "largest": max(map(len, groups), default=0),
    }
    indices = {i for i, v in enumerate(air) if v}
    for key in ("clear3", "clear5"):
        # Sealed cells are never on the grid boundary.
        for delta in (1, nx, nx * ny):
            indices = {
                i for i in indices if i - delta in indices and i + delta in indices
            }
        stats[key] = len(indices)
    return stats


def room_cells(size, air):
    """Opening by a 3×3×3 cube. Only retain space with volumetric evidence."""
    nx, ny, _ = size
    steps = (1, nx, nx * ny)
    centres = {i for i, v in enumerate(air) if v}
    # All inputs are strictly inside the original shell.
    for step in steps:
        centres = {i for i in centres if i - step in centres and i + step in centres}
    for step in steps:
        centres = {i + d for i in centres for d in (-step, 0, step)}
    return centres


def refine(
    size,
    volume,
    planes,
    *,
    cuts="",
    micro="",
    mobility=None,
    method="rooms",
    section_depth=None,
):
    """Carve only new sealed air, never alter any surviving material or exterior."""
    nx, ny, nz = size
    if (
        method not in ("direct", "decks", "rooms")
        or min(size) < 3
        or len(volume) != prod(size)
        or len(planes) != 4
        or any(len(m) != nx * nz or any(v not in (0, 1) for v in m) for m in planes)
    ):
        raise ValueError("expected four registered room plans")
    exterior = sections._exterior_air_mask(*size, volume)
    keep = sections._exterior_shell_mask(*size, volume, exterior)
    raster.protect_shapes(size, volume, cuts, keep)
    for i, _ in raster.packed_records(micro, 10, volume):
        keep[i] = 1
    occupied = bytearray(map(bool, volume))
    carved = bytearray(len(volume))
    by_plane = [0] * 4
    section_votes = 0
    if section_depth is not None and len(section_depth) != nx * ny:
        raise ValueError("wrong cutaway depth grid")
    for i, c in enumerate(volume):
        if keep[i] or (c & 15) != raster.ARMOUR:
            continue
        z, r = divmod(i, nx * ny)
        y, x = divmod(r, nx)
        k = (4 * y + 2) // ny
        j = z * nx + x
        if not planes[k][j] or (mobility == "Joint" and abs(x - nx // 2) <= 2):
            continue
        # The longitudinal section is an observation too.
        if abs(2 * z + 1 - nz) <= 1:
            # At the cut plane, a recessed face shows air in front of it.
            # Only agree with a cyan plan and a spatially supported recess.
            p = (ny - 1 - y) * nx + x
            if section_depth is None or any(
                not 0 <= section_depth[t] <= 128
                for t in (p, p + 1, p - 1, p + nx, p - nx)
            ):
                continue
            section_votes += 1
        if method != "direct":
            # Keep a floor between measured storeys and reject narrow cyan lines.
            if (4 * (y - 1) + 2) // ny != k:
                continue
            if not (planes[k][j - 1] or planes[k][j + 1]) or not (
                planes[k][j - nx] or planes[k][j + nx]
            ):
                continue
        occupied[i] = 0
        carved[i] = 1
        by_plane[k] += 1
    if method == "rooms":
        allowed = room_cells(
            size,
            bytearray(not v and not e for v, e in zip(occupied, exterior, strict=True)),
        )
        for i, v in enumerate(carved):
            if v and i not in allowed:
                occupied[i] = 1
                carved[i] = 0
    restored, components = sections._restore_connectivity(*size, occupied, carved)
    if components != 1 or not any(carved):
        raise ValueError("no connected room solution")
    changed = bytes(c if occupied[i] else 0 for i, c in enumerate(volume))
    if sections._exterior_air_mask(*size, changed) != exterior:
        raise ValueError("room opened to exterior")
    stats = measure(size, changed, exterior)
    stats.update(
        method=method,
        removed=sum(carved),
        candidates=by_plane,
        section_votes=section_votes,
        section_removed=sum(
            v for i, v in enumerate(carved) if abs(2 * (i // (nx * ny)) + 1 - nz) <= 1
        ),
        restored=restored,
        mask_sha256=hashlib.sha256(carved).hexdigest(),
    )
    return changed, stats
