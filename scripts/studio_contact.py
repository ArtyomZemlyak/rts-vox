"""Fit ambiguous 20 cm shell cells against the six first-contact maps of a GLB.

An offline refinement after clipping and before owner assignment. It never
moves the art, speculates about empty voxels, or chooses a functional role.
The ordinary volume test is authoritative inside the hull and at the joints.
"""

from itertools import pairwise, product
from math import ceil, floor

SAMPLES = 8
RAYS = SAMPLES**2
AXES = ((0, 2, 1), (0, 1, 2), (2, 1, 0))
NEAR = tuple(d for d in product((-1, 0, 1), repeat=3) if sum(map(abs, d)) == 1)
CUBE = tuple(product((-1, 0, 1), repeat=3))


def shift(p, d):
    return p[0] + d[0], p[1] + d[1], p[2] + d[2]


def sample(groups, size, mm, axes, *, samples=SAMPLES):
    """Scan both depth extrema at subcell centres, in integer millimetres."""
    a, b, c = axes
    width, height = size[a] * samples, size[b] * samples
    low, high = [size[c] * mm + 1] * (width * height), [-1] * (width * height)
    s = samples * 1000 / mm
    for group in groups:
        for _, _, faces in group:
            for poly in faces:
                pts = [(p[a] * s, p[b] * s, p[c] * 1000) for p in poly]
                x0, y0, z0 = pts[0]
                for (x1, y1, z1), (x2, y2, z2) in pairwise(pts[1:]):
                    ux, uy, vx, vy = x1 - x0, y1 - y0, x2 - x0, y2 - y0
                    det = ux * vy - uy * vx
                    if abs(det) < 1e-8:
                        continue
                    xs = range(max(0, floor(min(x0, x1, x2))), min(width, ceil(max(x0, x1, x2))))
                    for y in range(
                        max(0, floor(min(y0, y1, y2))), min(height, ceil(max(y0, y1, y2)))
                    ):
                        dy = y + 0.5 - y0
                        for x in xs:
                            dx = x + 0.5 - x0
                            u, v = (dx * vy - dy * vx) / det, (dy * ux - dx * uy) / det
                            if u < -1e-6 or v < -1e-6 or u + v > 1.000001:
                                continue
                            idx = x + y * width
                            z = round(z0 + u * (z1 - z0) + v * (z2 - z0))
                            low[idx] = min(low[idx], z)
                            high[idx] = max(high[idx], z)
    return width, low, high


class Column:
    """A fixed group of rays and the occupied cell depths along them."""

    def __init__(self, mm, image, i, j):
        width, low, high = image
        hits = [
            x + y * width
            for y in range(j * SAMPLES, (j + 1) * SAMPLES)
            for x in range(i * SAMPLES, (i + 1) * SAMPLES)
            if high[x + y * width] >= 0
        ]
        self.depths = ([low[r] for r in hits], [high[r] for r in hits])
        self.mm = mm
        self.indices = set()
        self.costs = {}

    def cost(self):
        # Keep the outline invariant. An empty column is not interchangeable
        # with a distant surface, even if a single ray has a very large error.
        if not self.indices:
            return None
        bounds = min(self.indices), max(self.indices) + 1
        if bounds not in self.costs:
            value = 0
            for pos, planes in zip(bounds, self.depths):
                expected = pos * self.mm
                for z in planes:
                    diff = abs(expected - z)
                    # Penalise misses of more than a cell. Limit the influence
                    # of an isolated far wall seen through a narrow slot.
                    value += min(diff, 8 * self.mm) + (self.mm if diff > self.mm else 0)
            self.costs[bounds] = value
        return self.costs[bounds]


def removable(p, cells):
    """Neighbouring faces must remain connected without leaving the 3^3 box."""
    contacts = {shift(p, d) for d in NEAR} & cells.keys()
    if not contacts:
        return False
    if len(contacts) == 1:
        return True
    outer = {shift(p, d) for d in CUBE if any(d)} & cells.keys()
    stack = [next(iter(contacts))]
    reached = set(stack)
    while stack:
        q = stack.pop()
        for d in NEAR:
            v = shift(q, d)
            if v in outer and v not in reached:
                reached.add(v)
                stack.append(v)
    return contacts <= reached


def calibrate(groups, size, mm, masks, choices):
    """Refine structural cells in place. Low/high occupancy gates are set by the importer."""
    if not choices:
        return
    by_pos = {p: i for i, mask in enumerate(masks) for p in mask}
    if len(by_pos) != sum(len(m) for m in masks):
        raise ValueError("overlapping rigid bodies before contact fitting")
    # Freeze all existing contacts, including open gaps at the boundary between links.
    candidates = {
        p: (i, code)
        for p, (i, code) in choices.items()
        if p[1]
        and (p in masks[i] or p not in by_pos)
        and all(by_pos.get(shift(p, d), i) == i for d in CUBE)
    }
    beams = {p: [] for p in candidates}
    for a, b, c in AXES:
        image = sample(groups, size, mm, (a, b, c))
        columns = {}
        for p, rays in beams.items():
            key = p[a], p[b]
            if key not in columns:
                columns[key] = Column(mm, image, *key)
            rays.append((columns[key], p[c]))
        for p in by_pos:
            col = columns.get((p[a], p[b]))
            if col is not None:
                col.indices.add(p[c])

    def gain(p):
        score = 0
        for col, k in beams[p]:
            before = col.cost()
            col.indices.symmetric_difference_update((k,))
            after = col.cost()
            col.indices.symmetric_difference_update((k,))
            if before is None or after is None:
                return 0
            score += before - after
        return score

    def safe(p, mask, i):
        if p in mask:
            return removable(p, mask)
        return any(shift(p, d) in mask for d in NEAR) and all(
            by_pos.get(shift(p, d), i) == i for d in CUBE
        )

    # Re-evaluate the three columns immediately before accepting each change.
    # Do not let a low-confidence cell flip back on the next sweep.
    for _ in range(4):
        order = sorted((-gain(p), p) for p in candidates)
        changed = False
        for negative, p in order:
            if -negative <= mm * RAYS // 8:
                break
            i, code = candidates[p]
            mask = masks[i]
            if gain(p) <= mm * RAYS // 8 or not safe(p, mask, i):
                continue
            if p in mask:
                del mask[p]
                del by_pos[p]
            else:
                mask[p] = code
                by_pos[p] = i
            for col, k in beams[p]:
                col.indices.symmetric_difference_update((k,))
            del candidates[p]
            changed = True
        if not changed:
            break
