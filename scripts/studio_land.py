"""Map-independent packed RangeHeightfield brushes. Coordinates are dm, arrays [z,x]."""

from dataclasses import dataclass
from heapq import heappop, heappush
from importlib import import_module
from itertools import count

import numpy as np


# RangeLayout stock defaults. A caller with retained objects must supply remaining
# capacities. A different engine configuration can pass its own limits.
WATER = 11
WATER_BUDGET = 262144
BLOCK_BUDGET = 384
_FIELDS = {"kind", "points", "radius", "delta", "level", "material", "strength"}
_KINDS = {"raise", "lower", "smooth", "flatten", "paint", "pond", "river", "grass"}


def _integer(value, lo, hi, name):
    if type(value) is not int or not lo <= value <= hi:
        raise ValueError(f"{name} must be an integer in {lo}..{hi}")
    return value


def _offset(fn, x, z):
    v = fn(int(x), int(z))
    if v is None:
        return 0
    if (type(v) is not int and not isinstance(v, np.integer)) or not -65535 <= int(v) <= 65535:
        raise ValueError("relief offset must be an integer number of dm")
    return int(v)


def ground_window(cells, cell, x, z, u, w, *, offset=None):
    """First free Y on [x,u) × [z,w). Matches RangeHeightfield::height.

    Keep products on two rows. Centre clamp, one final rounding and signed
    relief must have the same order as the engine, including for odd spacing.
    """
    h = np.asarray(cells, dtype=np.int32)
    _integer(cell, 2, 64, "cell")
    if h.ndim != 2 or not (0 <= x < u <= h.shape[1]*cell and 0 <= z < w <= h.shape[0]*cell):
        raise ValueError("invalid ground window")

    def axis(a, b, n):
        lo, t = np.divmod(np.clip(np.arange(a, b)-cell//2, 0, (n-1)*cell), cell)
        return lo, np.minimum(lo+1, n-1), t

    i, j, dx = axis(x, u, h.shape[1])
    out = np.empty((w-z, u-x), dtype=np.uint16 if offset is None else np.int32)
    # Narrow windows on large maps should not traverse the whole row.
    left, right = int(i[0]), int(j[-1])+1
    i -= left
    j -= left
    for k, (a, b, dz) in enumerate(zip(*axis(z, w, h.shape[0]))):
        row = h[a, left:right]*(cell-int(dz)) + h[b, left:right]*int(dz)
        out[k] = (row[i]*(cell-dx) + row[j]*dx + cell*cell//2)//(cell*cell)
        if offset is not None:
            out[k] += np.fromiter((_offset(offset, p, z+k) for p in range(x, u)),
                                  dtype=np.int32, count=u-x)
    return out


def water_spills(ground, wet, level):
    """A four-connected wet column can spill into a lower unseeded neighbour."""
    open_ = (~wet) & (ground < level)
    return any((a & b).any() for a, b in (
        (wet[1:], open_[:-1]), (wet[:-1], open_[1:]),
        (wet[:, 1:], open_[:, :-1]), (wet[:, :-1], open_[:, 1:])))


def _distance(points, radius, cell, shape):
    # Distance to the union of segments. A doubled-back stroke acts only once.
    def axis(k, n):
        lo = max(0, (min(p[k] for p in points)-radius)//cell)
        hi = min(n, (max(p[k] for p in points)+radius)//cell+1)
        return slice(lo, hi), np.arange(lo, hi, dtype=float)*cell+cell//2

    sx, xs = axis(0, shape[1])
    sz, zs = axis(1, shape[0])
    dist = np.full((len(zs), len(xs)), np.inf)
    a, b = points[0]
    for c, d in points:
        i, j = xs.searchsorted([min(a, c)-radius, max(a, c)+radius+1])
        k, l = zs.searchsorted([min(b, d)-radius, max(b, d)+radius+1])
        x, z = xs[None, i:j]-a, zs[k:l, None]-b
        dx, dz = c-a, d-b
        square = dx*dx+dz*dz
        if square:
            dot = x*dx+z*dz
            value = np.where(dot <= 0, x*x+z*z, np.where(
                dot >= square, (x-dx)**2+(z-dz)**2, (x*dz-z*dx)**2/square))
        else:
            value = x*x+z*z
        np.minimum(dist[k:l, i:j], value, out=dist[k:l, i:j])
        a, b = c, d
    return (sz, sx), xs, zs, dist


def _mean(h, window):
    # map_studio::apply_brush Smooth reads the centre and valid face neighbours.
    iz, ix = window
    a, b = iz.start, ix.start
    y, x = np.ogrid[a:iz.stop, b:ix.stop]
    total, size = h[window].copy(), np.ones(h[window].shape, np.int32)
    for dy, dx in ((-1, 0), (1, 0), (0, -1), (0, 1)):
        good = (y+dy >= 0) & (y+dy < len(h)) & (x+dx >= 0) & (x+dx < h.shape[1])
        total += h[(y+dy).clip(0, len(h)-1), (x+dx).clip(0, h.shape[1]-1)]*good
        size += good
    return total//size


def _details(mask, xs, zs, offset):
    if offset is None:
        return 0
    j, i = np.nonzero(mask)
    return np.fromiter((_offset(offset, xs[x], zs[z]) for z, x in zip(j, i)),
                       dtype=np.int32, count=len(i))


def _brush(h, m, window, xs, zs, d2, allowed, offset, kind, radius, strength,
           delta, level, material, top):
    patch = h[window]
    hit = allowed & (d2 <= radius*radius)
    if kind == "paint":
        m[window][hit] = material
        return
    old = patch[hit]
    if kind in ("raise", "lower"):
        rr = radius*radius
        step = np.maximum(1, np.floor((rr-d2[hit])*delta*strength/(100*rr))).astype(np.int32)
        new = old+step if kind == "raise" else old-step
    else:
        target = (_mean(h, window)[hit] if kind == "smooth" else
                  level-_details(hit, xs, zs, offset))
        new = (old*(100-strength)+target*strength)//100
    patch[hit] = np.clip(new, 1, top)


def _carve(h, m, labels, owner, window, xs, zs, d2, allowed, offset, points,
           radius, cell, level, depth, material, top):
    # Widen and pinch the two banks on different wavelengths. The stroke
    # stays the low axis. The shallow shelf ends in a raised, dry collar.
    x = (xs[None, :]-points[0][0])/radius
    z = (zs[:, None]-points[0][1])/radius
    width = .07*np.sin(2.3*(x+.57*z)) + .04*np.sin(3.6*(z-.62*x))
    q = np.maximum(0, np.sqrt(d2)-radius*width)-radius
    core = q <= 1.5*cell
    if (core & np.logical_not(allowed)).any():
        raise ValueError("water or dry bank touches protected terrain")
    occupied = labels[window]
    if (core & (occupied != 0)).any():
        raise ValueError("water banks overlap, use a continuous stroke")
    hit = (q < 3.5*cell) & allowed & (occupied == 0)
    t = np.clip((q[hit]/cell-1.5)/2, 0, 1)
    blend = 1-t*t*(3-2*t)
    gap = q[hit]
    rise = np.where(gap < 0, -depth*(1-((gap+radius)/radius)**2), np.minimum(2, 2*gap/cell))
    target = level+rise-_details(hit, xs, zs, offset)
    old = h[window][hit]
    new = np.floor(old+(target-old)*blend+.5)
    if new.size and (new.min() < 1 or new.max() > top):
        raise ValueError("water bed or bank outside packed height range")
    h[window][hit] = new
    m[window][q <= .75*cell] = material
    occupied[core] = owner


def _bounds(mask):
    rows = np.flatnonzero(mask.any(axis=1))
    if not len(rows):
        return None
    cols = np.flatnonzero(mask.any(axis=0))
    return (int(cols[0]), int(rows[0]), int(cols[-1])+1, int(rows[-1])+1)


def _tiles(owned, cell, x, z):
    # Never expand a map-sized rectangle just because a narrow stroke crosses
    # its diagonal. The cuts are on the source grid so no voxel is owned twice.
    bounds = _bounds(owned)
    if bounds is None:
        return
    l, t, r, b = bounds
    a = owned[t:b, l:r]
    x, z = x+l, z+t
    h, w = a.shape
    if a.size*cell*cell <= 512**2 and (a.size*cell*cell <= 128**2 or a.mean() >= .40):
        yield x*cell, z*cell, (x+w)*cell, (z+h)*cell
    elif w >= h:
        yield from _tiles(a[:, :w//2], cell, x, z)
        yield from _tiles(a[:, w//2:], cell, x+w//2, z)
    else:
        yield from _tiles(a[:h//2], cell, x, z)
        yield from _tiles(a[h//2:], cell, x, z+h//2)


def _connected(rows, points):
    # Union horizontal wet runs through positive-width overlaps in adjacent
    # rows. This gives the same connectivity as the four horizontal faces.
    parent = []

    def root(i):
        while parent[i] != i:
            parent[i] = parent[parent[i]]
            i = parent[i]
        return i

    above, last = [], -2
    for z in sorted(rows):
        if z != last+1:
            above = []
        line = []
        for left, right in sorted(rows[z]):
            if line and line[-1][1] == left:
                line[-1][1] = right
            else:
                line.append([left, right, len(parent)])
                parent.append(len(parent))
        k = 0
        for begin, end, idx in line:
            while k < len(above) and above[k][1] <= begin:
                k += 1
            p = k
            while p < len(above) and above[p][0] < end:
                parent[root(above[p][2])] = root(idx)
                p += 1
        above, last = line, z
    if not parent or any(root(i) != root(0) for i in range(1, len(parent))):
        raise ValueError("water bed is dry or disconnected after relief")
    for x, z in points:
        if not any(a <= x < b for a, b in rows.get(z, ())):
            raise ValueError("water stroke has a dry control point")


@dataclass
class _Layer:
    depth: np.ndarray
    x: int
    z: int
    level: int
    start: int
    end: int
    volume: int
    cost: int
    blocked: bool

    def box(self):
        h, w = self.depth.shape
        return (self.x, self.level-self.end, self.z, self.x+w, self.level-self.start,
                self.z+h, WATER)

    def split(self):
        # In solid terrain a bounding box may contain dry cells. The engine
        # skips them while seeding, but still charges its entire XYZ volume.
        h, w = self.depth.shape
        cuts = []
        if w > 1:
            cuts.append(((self.depth[:, :w//2], self.x, self.z, self.start, self.end),
                         (self.depth[:, w//2:], self.x+w//2, self.z, self.start, self.end)))
        if h > 1:
            cuts.append(((self.depth[:h//2], self.x, self.z, self.start, self.end),
                         (self.depth[h//2:], self.x, self.z+h//2, self.start, self.end)))
        if not self.blocked and self.end > self.start+1:
            mid = (self.start+self.end)//2
            cuts.append(((self.depth, self.x, self.z, self.start, mid),
                         (self.depth, self.x, self.z, mid, self.end)))
        pairs = [tuple(_layer(a, x, z, self.level, lo, hi) for a, x, z, lo, hi in cut)
                 for cut in cuts]
        return min(pairs, key=lambda pair: sum(p.cost for p in pair))


def _layer(depth, x, z, level, start, end):
    # Each candidate has a wet voxel on both sides of its split before
    # trimming. A vertical split always includes the deepest occupied cell.
    l, t, r, b = _bounds(depth > start)
    d = depth[t:b, l:r]
    end = min(end, int(d.max()))
    volume = int(np.clip(d-start, 0, end-start).sum(dtype=np.int64))
    return _Layer(d, x+l, z+t, level, start, end, volume, d.size*(end-start), bool(d.min() < 0))


def _pack(layers, budget, limit):
    queue, serial = [], count()
    total = 0

    def push(a):
        nonlocal total
        total += a.cost
        heappush(queue, (not a.blocked, a.volume-a.cost, next(serial), a))

    for layer in layers:
        push(layer)
    while queue and (queue[0][-1].blocked or total > budget):
        if len(queue) >= limit:
            raise ValueError(f"water needs more than {limit} blocks for seed budget {budget}")
        item = heappop(queue)[-1]
        total -= item.cost
        for child in item.split():
            push(child)
    if len(queue) > limit:
        raise ValueError(f"water exceeds block budget {limit}")
    # Fill the lowest strata first, including when two neighbours have
    # different seed depths. No block cuts a neighbouring command's bank.
    return sorted((entry[-1].box() for entry in queue), key=lambda box: (box[1], box[2], box[0]))


def _water(h, cell, offset, labels, basins, budget, limit, width, height):
    layers = []
    volume = 0
    for owner, (window, level, points) in enumerate(basins, 1):
        rows = {}
        mask = labels[window] == owner
        for x, z, u, w in _tiles(mask, cell, window[1].start, window[0].start):
            u, w = min(u, width), min(w, height)
            # One voxel of real neighbouring terrain, also across tile seams.
            l, t, r, b = max(0, x-1), max(0, z-1), min(width, u+1), min(height, w+1)
            ground = ground_window(h, cell, l, t, r, b, offset=offset).astype(np.int32, copy=False)
            owned = labels[np.arange(t, b)[:, None]//cell, np.arange(l, r)[None, :]//cell] == owner
            wet = owned & (ground < level)
            if ((l == 0 and wet[:, 0].any()) or (t == 0 and wet[0].any())
                    or (r == width and wet[:, -1].any()) or (b == height and wet[-1].any())
                    or (wet & (ground <= 0)).any()):
                raise ValueError("water reaches the world boundary")
            if water_spills(ground, wet, level):
                raise ValueError("water spill through the bank after relief")
            inner = np.s_[z-t:w-t, x-l:u-l]
            wet = wet[inner]
            if not wet.any():
                continue
            # -1 forbids even the dry part of a seed box from crossing the
            # owned footprint. This keeps curved channels disjoint.
            depth = np.where(owned[inner], np.maximum(0, level-ground[inner]), -1)
            layer = _layer(depth, x, z, level, 0, level)
            volume += layer.volume
            if volume > budget:
                raise ValueError(f"water volume exceeds seed budget {budget}")
            layers.append(layer)
            if len(layers) > limit:
                raise ValueError(f"water exceeds block budget {limit}")
            ys, edges = np.nonzero(np.diff(wet, axis=1, prepend=False, append=False))
            for j, a, c in zip(ys[::2], edges[::2], edges[1::2]):
                rows.setdefault(z+int(j), []).append((x+int(a), x+int(c)))
        _connected(rows, points)
    return _pack(layers, budget, limit)


def apply(heights, materials, cell, commands, *, protected=None, offset=None, ceiling=1024,
          water_budget=WATER_BUDGET, block_budget=BLOCK_BUDGET, grass=None, extent=None):
    """Apply one ordered batch atomically. Return half-open XYZ water boxes.

    A stroke samples its polyline once per grid centre. Points and vertical
    values are integer dm. Water changes the bed immediately and is seeded
    against the final surface, so a later breach aborts the entire edit.
    The caller supplies a sample-space protection mask and remaining budgets.
    extent=(width, depth) gives the remaining world dm from the field origin,
    clipping partial cells along the high X/Z limits. Samples stay centred.
    Grass is an optional uint8 override grid. Zero inherits the survey,
    1..100 sets density, 255 clears it. Placement and forest belong to the caller.
    """
    _integer(cell, 2, 64, "cell")
    top = min(4095, _integer(ceiling, 2, 2**31-1, "ceiling")-1)
    _integer(water_budget, 0, 2**63-1, "water_budget")
    _integer(block_budget, 0, 2**63-1, "block_budget")
    if not isinstance(commands, list) or (offset is not None and not callable(offset)):
        raise ValueError("expected a command list and optional callable relief offset")
    for grid, dtype in ((heights, np.int32), (materials, np.uint8)):
        if (not isinstance(grid, np.ndarray) or grid.ndim != 2 or grid.dtype != dtype
                or not grid.flags.writeable or not 1 <= grid.size <= 2_000_000):
            raise ValueError("expected writable packed int32 heights and uint8 materials")
    if (materials.shape != heights.shape or np.shares_memory(heights, materials)
            or heights.min() < 1 or heights.max() > top):
        raise ValueError("invalid packed grid shapes, storage or elevations")
    height, width = (n*cell for n in heights.shape)
    if extent is not None:
        if not isinstance(extent, (tuple, list)) or len(extent) != 2:
            raise ValueError("expected extent=(width, depth) in local dm")
        width = min(width, _integer(extent[0], width-cell+1, 2**31-1, "width"))
        height = min(height, _integer(extent[1], height-cell+1, 2**31-1, "depth"))
    if protected is not None and (not isinstance(protected, np.ndarray) or protected.dtype != bool
            or protected.shape != heights.shape or np.shares_memory(protected, heights)
            or np.shares_memory(protected, materials)):
        raise ValueError("expected independent bool protected mask matching the grid")
    if grass is not None and (not isinstance(grass, np.ndarray) or grass.dtype != np.uint8
            or not grass.flags.writeable or grass.shape != heights.shape
            or any(np.shares_memory(grass, grid) for grid in (heights, materials, protected)
                   if grid is not None) or ((grass > 100) & (grass != 255)).any()):
        raise ValueError("expected independent uint8 grass overrides matching the grid")
    # The assembler owns the terrain palette. Keep the import lazy so the
    # standalone numerical tools can use ground_window without the editor.
    surfaces = import_module(f"{__package__}.asset-studio" if __package__ else "asset-studio").SURFACES
    if not np.isin(materials, list(surfaces.values())).all():
        raise ValueError("invalid packed terrain material")
    if not commands:
        return []
    h, m = heights.copy(), materials.copy()
    density = None if grass is None else grass.copy()
    basins, labels = [], None
    for index, cmd in enumerate(commands):
        try:
            if isinstance(cmd, dict) and cmd.get("kind") in ("forest", "place"):
                continue
            if (not isinstance(cmd, dict) or set(cmd)-_FIELDS
                    or not isinstance(cmd.get("kind"), str) or cmd["kind"] not in _KINDS):
                raise ValueError("unknown terrain command or field")
            kind, points = cmd["kind"], cmd.get("points")
            water = kind in ("pond", "river")
            if not isinstance(points, list) or not points:
                raise ValueError("expected a nonempty list of [x,z] points")
            for point in points:
                if not isinstance(point, list) or len(point) != 2:
                    raise ValueError("invalid stroke point")
                _integer(point[0], 0, width-1, "x")
                _integer(point[1], 0, height-1, "z")
            if kind == "river" and all(p == points[0] for p in points):
                raise ValueError("river needs a path with distinct endpoints or bends")
            radius = _integer(cmd.get("radius"), cell if water else 1, 2**31-1, "radius")
            strength = _integer(cmd.get("strength", 100), 0 if kind == "grass" else 1, 100, "strength")
            delta, level, material = None, None, None
            if water or kind in ("raise", "lower"):
                delta = _integer(cmd.get("delta"), 1, 4095, "delta")
            if water or kind == "flatten":
                level = _integer(cmd.get("level"), 1, top, "level")
            if water or kind == "paint":
                material = cmd.get("material", surfaces["sand"] if water else None)
                if type(material) is not int or material not in surfaces.values():
                    raise ValueError("unknown dry terrain material")
            if water and not delta < level <= top-2:
                raise ValueError("water needs room below the surface and above its bank")
            reach = (12*radius+9)//10+4*cell if water else radius
            window, xs, zs, d2 = _distance(points, reach, cell, h.shape)
            allowed = True if protected is None else ~protected[window]
            if kind == "grass":
                if density is None:
                    raise ValueError("grass needs a uint8 override grid")
                density[window][allowed & (d2 <= radius*radius)] = strength or 255
            elif water:
                if labels is None:
                    labels = np.zeros(h.shape, np.int32)
                basins.append((window, level, points))
                _carve(h, m, labels, len(basins), window, xs, zs, d2, allowed,
                       offset, points, radius, cell, level, delta, material, top)
            else:
                _brush(h, m, window, xs, zs, d2, allowed, offset, kind, radius,
                       strength, delta, level, material, top)
        except ValueError as error:
            raise ValueError(f"terrain command {index} ({cmd.get('kind') if isinstance(cmd, dict) else '?'}): "
                             f"{error}") from error
    boxes = _water(h, cell, offset, labels, basins, water_budget, block_budget, width, height) if basins else []
    heights[:] = h
    materials[:] = m
    if density is not None:
        grass[:] = density
    return boxes
