"""Cross-check quantised depth against the visual hull before removing any cell."""

from math import prod

if __package__:
    from . import asset_studio_image_sections as sections
else:
    import asset_studio_image_sections as sections

VIEWS = ("front", "top", "side")
KEY = (255, 0, 255)


def read_maps(size, masks, depth_masks, raw):
    nx, ny, nz = size
    maps, alignment = {}, {}
    for view in (*VIEWS, "section"):
        a, b = masks[view], depth_masks[view]
        w, h = {"front": (nz, ny), "top": (nx, nz)}.get(view, (nx, ny))
        if len(a) != w * h or len(b) != w * h or len(raw[view]) != 12 * w * h:
            raise ValueError(f"{view}: invalid range grid")
        common = sum(v & t for v, t in zip(a, b))
        overlap = common / max(1, sum(a) + sum(b) - common)
        panel = raw[view]
        values = [-1] * len(a)
        for i, hit in enumerate(a):
            if not hit or not b[i]:
                continue
            start = 6 * (2 * w * (i // w) + i % w)
            samples = []
            for j in (start, start + 3, start + w * 6, start + w * 6 + 3):
                pixel = panel[j : j + 3]
                if max(pixel) - min(pixel) <= 24:
                    samples.append(sum(pixel) // 3)
            if len(samples) >= 3:
                values[i] = sum(samples) // len(samples)
        good = [v for v in values if v >= 0]
        accepted = (
            overlap >= 0.92
            and len(good) >= 0.88 * common
            and good
            and max(good) - min(good) >= 60
        )
        alignment[view] = {
            "iou": round(overlap, 4),
            "valid": len(good),
            "accepted": bool(accepted),
        }
        if not accepted:
            if view == "section":
                maps[view] = [-1] * len(a)
                continue
            raise ValueError(
                f"{view}: unregistered or invalid grayscale range ({overlap:.1%})"
            )
        # A median cross removes isolated highlights, never fill missing pixels.
        cleaned = values.copy()
        for i, v in enumerate(values):
            if v < 0:
                continue
            nearby = sorted(
                values[j]
                for j in (i - w, i - 1, i, i + 1, i + w)
                if 0 <= j < w * h and abs(j % w - i % w) <= 1 and values[j] >= 0
            )
            if len(nearby) >= 3:
                cleaned[i] = nearby[len(nearby) // 2]
        maps[view] = cleaned
    return maps, alignment


def rays(size, hull):
    nx, ny, nz = size
    lines = [[[] for _ in range(prod(size) // axis)] for axis in size]
    for i, c in enumerate(hull):
        if not c:
            continue
        z, r = divmod(i, nx * ny)
        y, x = divmod(r, nx)
        lines[0][(ny - 1 - y) * nz + z].append(x)
        lines[1][x + nx * z].append(y)
        lines[2][(ny - 1 - y) * nx + x].append(z)
    return lines


def oblique(size, hull, pixels, edge, camera):
    """Additional silhouette in a known view. Coordinates are normalized to 1000."""
    import math

    if (
        not isinstance(camera, (list, tuple))
        or len(camera) != 6
        or not all(type(v) is int for v in camera)
    ):
        raise ValueError(
            "oblique view needs azimuth, elevation and four crop coordinates"
        )
    az, el, left, top, right, bottom = camera
    if not (
        -180 <= az <= 180
        and -80 <= el <= 80
        and 0 <= left < right <= 1000
        and 0 <= top < bottom <= 1000
    ):
        raise ValueError("invalid oblique camera or crop")
    nx, ny, _nz = size
    mask = bytearray(edge * edge)
    x0 = y0 = edge
    x1 = y1 = -1
    for y in range(edge * top // 1000, edge * bottom // 1000):
        for x in range(edge * left // 1000, edge * right // 1000):
            r, g, b = pixels[y * edge + x]
            if min(r, b) - g <= 85:
                mask[y * edge + x] = 1
                x0 = min(x0, x)
                x1 = max(x1, x)
                y0 = min(y0, y)
                y1 = max(y1, y)
    area = (x1 - x0 + 1) * (y1 - y0 + 1)
    if min(x1 - x0, y1 - y0) < 32 or not 0.16 < sum(mask) / area < 0.99:
        raise ValueError("expected an isolated oblique sprite on magenta")
    points = [
        (i, i % nx, i // nx % ny, i // (nx * ny)) for i, c in enumerate(hull) if c
    ]
    votes = bytearray(len(hull))
    for da, de in ((0, 0), (-2, 2), (2, -2), (-2, -2), (2, 2)):
        a, b = math.radians(az + da), math.radians(el + de)
        c, s, u, v = math.cos(a), math.sin(a), math.sin(b), math.cos(b)
        projected = [
            (i, c * x - s * z, u * (s * x + c * z) - v * y) for i, x, y, z in points
        ]
        l, r = min(p[1] for p in projected), max(p[1] for p in projected)
        t, d = min(p[2] for p in projected), max(p[2] for p in projected)
        scale = (x1 - x0 + 1) / (r - l + abs(c) + abs(s))
        dx = (x0 + x1 + 1 - scale * (l + r)) / 2
        dy = (y0 + y1 + 1 - scale * (t + d)) / 2
        for i, x, y in projected:
            a, b = math.floor(dx + scale * x), math.floor(dy + scale * y)
            if not (0 <= a < edge and 0 <= b < edge and mask[a + edge * b]):
                votes[i] += 1
    outside = bytes(v >= 4 for v in votes)
    if sum(outside) > 0.4 * len(points):
        raise ValueError("oblique mask incompatible with projected hull")
    return outside


def fit(size, hull, maps, mode, mobile=False, mobility=None, guide=None):
    """Retreat only inside existing spans. Projection witnesses are verified again after carving."""
    nx, ny, nz = size
    if (mode not in ("facets", "range", "fusion", "oblique")
            or min(size) < 1 or max(size) > 128 or len(hull) != prod(size)):
        raise ValueError("invalid projection fit request")
    if mode == "oblique" and (guide is None or len(guide) != len(hull)):
        raise ValueError("oblique fit needs a concept and camera")
    lines = rays(size, hull)
    margins = [bytearray(len(hull)) for _ in size]
    widths = [bytearray(len(hull)) for _ in size]
    recession = bytearray(len(hull))
    info = {}
    for axis, (name, length, step, columns) in enumerate(
        zip(VIEWS, size, (1, nx, nx * ny), lines)
    ):
        misses, good = 0, 0
        field = bytearray(len(hull))
        for j, ray in enumerate(columns):
            if not ray:
                continue
            if axis == 0:
                row, z = divmod(j, nz)
                base = nx * (ny - 1 - row + ny * z)
            elif axis == 1:
                z, x = divmod(j, nx)
                base = x + z * nx * ny
            else:
                row, x = divmod(j, nx)
                base = x + nx * (ny - 1 - row)
            # Do not let a distant second component inflate a local radius.
            start = 0
            for end in range(1, len(ray) + 1):
                if end < len(ray) and ray[end] == ray[end - 1] + 1:
                    continue
                for pos in range(start, end):
                    p = base + ray[pos] * step
                    margins[axis][p] = min(pos - start, end - 1 - pos)
                    widths[axis][p] = end - start
                start = end
            v = maps[name][j] if maps else -1
            if v < 0:
                continue
            target = (v * (length - 1) + 127) // 255
            tolerance = max(2, length // 12)
            if target > ray[-1] + tolerance or target < ray[0] - tolerance:
                misses += 1
                continue
            good += 1
            # Grey levels are quantised. Stay inside the first contiguous span
            # and limit uncertain depth to at most one quarter of that span.
            n = widths[axis][base + ray[-1] * step]
            cut = min(n // 4, max(0, ray[-1] - target - max(1, length // 32)))
            for k in range(cut):
                i = base + ray[-1 - k] * step
                field[i] = cut - k
                if axis == 2 and len(ray) == n and abs(ray[0] + ray[-1] + 1 - nz) <= 2:
                    i = base + ray[k] * step
                    field[i] = cut - k
        accepted = mode not in ("fusion", "oblique") or good >= misses
        if accepted:
            for i, depth in enumerate(field):
                if depth:
                    recession[i] = max(recession[i], depth)
        info[name] = {"outside": misses, "usable": good, "accepted": accepted}
    # A reliable calibrated set may resolve concavities hidden from the hero.
    # Require consensus across all three cameras, never just one bright panel.
    calibrated = maps is not None and all(
        v["usable"] > 0 and v["usable"] >= 9 * v["outside"] for v in info.values()
    )
    carved = bytearray(len(hull))
    body = bytearray(hull)
    for i, c in enumerate(hull):
        if not c:
            continue
        y = i // nx % ny
        # The wheel splitter measures the lower half of an outboard arc.
        # Neither the arch nor its mounting row may retreat into that arc.
        if mobility == "Wheels" and y <= ny // 2 + 1:
            continue
        if mobile and y < 4:
            continue
        # Intersections of orthographic masks overfill diagonal corners.
        # Bound the bevel by the shorter of the two occupied spans.
        slope = 3 if mode == "fusion" else 5
        score = max(
            min(widths[a][i], widths[b][i])
            - slope * (margins[a][i] + margins[b][i] + 1)
            for a, b in ((0, 1), (0, 2), (1, 2))
        )
        trim = {
            "facets": score > 0,
            "range": bool(recession[i]),
            "fusion": score > 0 or (recession[i] and score >= -4),
            "oblique": False,
        }[mode]
        if mode == "oblique":
            if mobility == "Joint" and abs(i % nx - nx // 2) <= 3:
                continue
            trim = (calibrated and recession[i]) or (
                guide[i]
                and (
                    score >= -14
                    or recession[i]
                    or max(margins[a][i] for a in range(3)) <= 4
                )
            )
        if trim:
            carved[i] = 1
            body[i] = 0
    if mode in ("fusion", "oblique"):
        # Reject a cut without support from other cells on the surface.
        # Test a frozen proposal, so a scan direction cannot bias the result.
        proposed = carved.copy()
        for i, v in enumerate(proposed):
            if not v:
                continue
            adjacent = sections._neighbors6(i, nx, ny, nz, nx * ny)
            if sum(proposed[j] for j in adjacent) < 3:
                carved[i] = 0
                body[i] = 1
    # Roll back spans that would lose their sole witness. Repeat the check
    # with a fresh projection after restoring the connecting bridges.
    after = rays(size, body)
    restore = bytearray(len(hull))
    for i, v in enumerate(carved):
        if not v:
            continue
        z, r = divmod(i, nx * ny)
        y, x = divmod(r, nx)
        if (
            not after[0][(ny - 1 - y) * nz + z]
            or not after[1][x + nx * z]
            or not after[2][(ny - 1 - y) * nx + x]
        ):
            restore[i] = 1
    for i, v in enumerate(restore):
        if v:
            body[i] = 1
            carved[i] = 0
    if mode in ("fusion", "oblique"):
        # Suppress single-cell pits and knife-edge fins after witness repair.
        stable = body.copy()
        for i, v in enumerate(carved):
            if (
                v
                and sum(stable[j] for j in sections._neighbors6(i, nx, ny, nz, nx * ny))
                >= 4
            ):
                body[i] = 1
                carved[i] = 0
    bridges, groups = sections._restore_connectivity(*size, body, carved)
    if groups != 1 or any(
        bool(a) != bool(b)
        for src, dst in zip(lines, rays(size, body))
        for a, b in zip(src, dst)
    ):
        raise ValueError("projection fit lost a silhouette or disconnected the body")
    return bytes(body), {
        "mode": mode,
        "removed": sum(carved),
        "rescued": sum(restore),
        "bridges": bridges,
        "views": info,
        "calibrated": calibrated,
    }
