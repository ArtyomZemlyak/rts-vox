"""Reproject actual convex surfaces and their collision volumes on the same grid.

Every open hole counts against both masks. The visual footprint is measured
from the GLB faces without using the compiler's clipping or ownership logic.
No renderer, AI model or GPU is involved in this check.
"""

from __future__ import annotations

from itertools import chain
from math import ceil

from mesh_to_studio import cell_id, require

PLANES = {"top": (0, 2), "side": (0, 1), "front": (2, 1)}


def convex(points):
    def chain_half(items):
        stack = []
        for p in items:
            while len(stack) > 1:
                a, b = stack[-2:]
                if (b[0] - a[0]) * (p[1] - a[1]) > (b[1] - a[1]) * (p[0] - a[0]):
                    break
                stack.pop()
            stack.append(p)
        return stack[:-1]

    pts = sorted(set(points))
    return chain_half(pts) + chain_half(reversed(pts))


def row_bits(a, b):
    return ((1 << b) - 1) ^ ((1 << a) - 1)


def silhouette(groups, size, mm, samples, axes):
    x, y = axes
    scale = 1000 * samples / mm
    rows = [0] * (size[y] * samples)
    for _, _, faces in chain.from_iterable(groups):
        shape = convex((p[x] * scale, p[y] * scale) for f in faces for p in f)
        if len(shape) < 3:
            continue
        spans = {}
        for i, (u, v) in enumerate(shape):
            a, b = shape[i - 1]
            if abs(v - b) < 1e-10:
                continue
            u0, v0, u1, v1 = (a, b, u, v) if v > b else (u, v, a, b)
            for k in range(max(0, ceil(v0 - 0.5)), min(len(rows), ceil(v1 - 0.5))):
                p = u0 + (k + 0.5 - v0) * (u1 - u0) / (v1 - v0)
                spans.setdefault(k, []).append(p)
        for k, edges in spans.items():
            left = max(0, ceil(min(edges) - 0.5))
            right = min(size[x] * samples, ceil(max(edges) - 0.5))
            if left < right:
                rows[k] |= row_bits(left, right)
    return rows


def physical(cells, size, samples, axes):
    x, y = axes
    rows = [0] * size[y]
    for p in cells:
        rows[p[y]] |= row_bits(samples * p[x], samples * p[x] + samples)
    return [v for v in rows for _ in range(samples)]


def compare(a, b):
    require(len(a) == len(b), "projection bounds disagree")
    count = lambda rows: sum(row.bit_count() for row in rows)
    both = count(x & y for x, y in zip(a, b))
    show = count(a)
    hit = count(b)
    require(min(show, hit) > 0, "cannot audit an empty silhouette")
    return {
        "iou": round(both / (show + hit - both), 5),
        "visual_covered": round(both / show, 5),
        "solid_covered": round(both / hit, 5),
    }


def audit(groups, body, size, mm, info, void):
    nx, ny, nz = size
    cells = [
        (x, y, z)
        for z in range(nz)
        for y in range(ny)
        for x in range(nx)
        if body[cell_id((x, y, z), size)]
    ]
    scores = {}
    for view, axes in PLANES.items():
        surface = silhouette(groups, size, mm, 8, axes)
        occupied = physical(cells, size, 8, axes)
        scores[view] = compare(surface, occupied)
    # Count the interior cells between physical floor and roof at each station.
    # Measure only within the hollow box, excluding limbs and the upper crown.
    solid = air = match = expected = 0
    for x in range(nx):
        station = (x + 0.5) * mm / 100
        if not info.lo + 4 < station < info.hi - 4:
            continue
        roof = info.roof(station)
        px = info.pix(station)
        if not info.iris and 39 <= station <= 61:
            continue
        span = info.width(station) - 5
        for z in range(nz):
            offset = (z + 0.5) * mm / 100 - info.cz
            if abs(offset) > span:
                continue
            py = info.cy + round(offset / (0.21 if info.iris else 0.233))
            for y in range(ny):
                level = (y + 0.5) * mm / 100
                if not info.floor + 3 < level < roof - 4:
                    continue
                on = bool(body[cell_id((x, y, z), size)])
                solid += on
                air += not on
                if abs(level - (39 if info.iris else 19)) < 1 and void(info.section[py * 950 + px]):
                    expected += 1
                    match += not on
    require(solid and air, "no internal machinery or no voids")
    return {
        "pitch_mm": mm,
        "silhouette_samples_per_axis": 8,
        "silhouettes": scores,
        "bays": {
            "occupied": solid,
            "empty": air,
            "section_open": expected,
            "preserved_open": match,
        },
    }
