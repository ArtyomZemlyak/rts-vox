"""Natural banks for one river in a complete, replayable Studio plan.

No output or source discovery here. The world command owns file protections,
catalogue validation and the editor's embedded history.
"""
from array import array

import numpy as np

if __package__:
    from . import studio_land as land, studio_map as maps, studio_sites as sites
else:
    import studio_land as land
    import studio_map as maps
    import studio_sites as sites


def options(sub):
    sub.description = ("Create a NEW complete .json plan with one natural river. "
                       "World coordinates and distances in dm. All rectangles exclude X1 and Z1.")
    sub.add_argument("--river", type=int, help="1-based command index. Optional for a single river")
    sub.add_argument("--radius", type=int, nargs="+", help="try up to 16 radii in order, default unchanged")
    sub.add_argument("--reseat", type=int, default=0, metavar="DM",
                     help="allow bounded search for individual props up to this distance (0..700)")
    for name, help_text in (("dry", "require a clear flat dry area"),
                            ("ford", "cross along Z with dry ends and 1..2 dm of water"),
                            ("ford-x", "cross along X under the same conditions")):
        sub.add_argument("--"+name, type=int, nargs=4, action="append", default=[],
                         metavar=("X0", "Z0", "X1", "Z1"), help=help_text+" (repeatable)")
    sub.add_argument("--max-water", type=int, help="maximum total seed box volume including base water")
    sub.add_argument("--max-blocks", type=int, help="maximum total physical blocks including base objects")


def _overlap(a, b):
    return a[0] < b[2] and b[0] < a[2] and a[1] < b[3] and b[1] < a[3]


def _routes(p, args):
    routes = []
    area = 0
    ox, oz = p["origin"]
    width = min(p["size"][0], ox + p["cols"]*p["cell"])
    depth = min(p["size"][2], oz + p["rows"]*p["cell"])
    for mode in ("dry", "ford", "ford_x"):
        for rect in getattr(args, mode):
            x, z, u, w = rect
            if not (ox <= x < u <= width and oz <= z < w <= depth):
                raise ValueError(f"Route outside editable ground: {rect}")
            area += (u-x)*(w-z)
            if len(routes) >= 32 or area > 2_000_000:
                raise ValueError("At most 32 route windows and 2,000,000 dm² combined")
            if any((mode == "dry") != (kind == "dry") and _overlap(rect, other)
                   for kind, other in routes):
                raise ValueError("Dry and ford windows must be disjoint")
            for tx, _, tz, _ in p.get("trees", ()):
                if _overlap(rect, (tx-4, tz-4, tx+5, tz+5)):
                    raise ValueError(f"Base tree on route {rect}")
            routes.append((mode, tuple(rect)))
    return routes


def _spans(water, bed):
    """One component must connect the left and right edges of the ford.

    Each column holds one contiguous vertical interval, checked by the
    caller. Neighbours share a face only if their Y intervals overlap.
    Non-spanning puddles and islands elsewhere do not disqualify a channel.
    """
    width = water.shape[1]
    wet = bytearray((water > 0).tobytes())
    lo = memoryview(bed.ravel())
    hi = memoryview((bed + water).ravel())
    stack = array("I")
    for start in range(0, len(wet), width):
        if not wet[start]:
            continue
        wet[start] = 0
        stack.append(start)
        while stack:
            i = stack.pop()
            x = i % width
            if x == width-1:
                return True
            # No wrap at the left edge. The right edge exits above.
            for j in (i-width, i+width, i+1, i-1 if x else i):
                if (0 <= j < len(wet) and wet[j]
                        and lo[i] < hi[j] and lo[j] < hi[i]):
                    wet[j] = 0
                    stack.append(j)
    return False


def _clearance(p, heights, rows, routes):
    """Probe the final interpolated terrain, including signed detail offsets.

    Packing can include solid earth inside the paid rectangular water boxes.
    Depth is the exposed intersection of each vertical interval, never the
    volume charged to the authoring budget.
    """
    ox, oz = p["origin"]
    offset = maps.residual(p)
    depths = []
    for mode, rect in routes:
        x, z, u, w = rect
        y = land.ground_window(heights, p["cell"], x-ox, z-oz, u-ox, w-oz,
                               offset=offset).astype(np.int32, copy=False)
        if y.min() < 1 or y.max() >= p["size"][1]:
            raise ValueError(f"Ground outside world at {rect}")
        # A ford admits the two layers immediately above each local bed.
        # Union their occupancy independently of box order and overlap.
        if mode != "dry":
            lower = np.zeros_like(y, dtype=bool)
            upper = np.zeros_like(y, dtype=bool)
        for a, bottom, c, r, end, b, material, *_ in rows:
            if not _overlap(rect, (a, c, r, b)):
                continue
            if material != 11 or mode == "dry":
                raise ValueError(f"Occupied route at {rect}")
            part = np.s_[max(c, z)-z:min(b, w)-z, max(a, x)-x:min(r, u)-x]
            bed = y[part]
            if np.any(end > bed + 2):
                raise ValueError(f"Ford depths outside 1..2 dm at {rect}")
            lower[part] |= (bottom <= bed) & (bed < end)
            upper[part] |= (bottom <= bed + 1) & (bed + 1 < end)
        if mode == "dry":
            if y.max() != y.min():
                raise ValueError(f"Dry route is not level at {rect}")
            continue
        if np.any(upper & ~lower):
            raise ValueError(f"Discontinuous water above the bed at {rect}")
        water = np.add(lower, upper, dtype=np.int32)
        if mode == "ford_x":
            water, y = water.T, y.T
        lanes = water.max(axis=0)
        bounds = int(lanes.min()), int(lanes.max())
        if bounds[0] < 1 or bounds[1] > 2:
            raise ValueError(f"Ford depths {bounds} outside 1..2 dm at {rect}")
        if water[0].any() or water[-1].any():
            raise ValueError(f"Ford needs dry approaches at both ends of {rect}")
        if not _spans(water, y):
            raise ValueError(f"Disconnected wet lanes at {rect}")
        if any((np.abs(np.diff(y, axis=i)) > 1).any() for i in (0, 1)):
            raise ValueError(f"Step exceeds 1 dm at {rect}")
        depths.append(bounds)
    return depths


def _shifts(distance):
    # Integer probes, sorted radially. Include one dm and the exact outer
    # distance even on a very coarse grid. At most 19 x 19 probes per prop.
    if not distance:
        return [(0, 0)]
    axis = {0, 1} | {(i*distance+7)//8 for i in range(1, 9)}
    axis |= {-n for n in axis}
    ranked = sorted((x*x+z*z, x, z) for x in axis for z in axis if x*x+z*z <= distance*distance)
    return [(x, z) for _, x, z in ranked]


def _reseat(commands, layers, distance, routes):
    p, old, base, _, reserved = layers
    landscape = [cmd for cmd in commands if cmd["kind"] not in ("place", "forest")]
    patch, rows, _ = maps.compile_plan(maps.wrap(p, landscape), *layers)
    h = np.asarray(patch["heights"], np.int32).reshape(base.shape)
    m = np.asarray(patch["materials"], np.uint8).reshape(base.shape)
    mask = reserved.copy()
    for x, _, z, u, _, w, *_ in rows[len(old):]:
        maps.cover(mask, p, x, z, u, w)
    limits = dict(p, blockBudget=p["blockBudget"]-len(rows)+len(old))
    shifts = _shifts(distance)
    revised = list(commands)
    width, _, depth = p["size"]

    def placements(index, cmd):
        asset = p["models"][cmd["model"]]
        parts = sites.stamp(asset, 0, 0, 0, cmd["yaw"], cmd["scale"])
        for dx, dz in shifts:
            x, z = cmd["x"]+dx, cmd["z"]+dz
            if not (0 <= x < width and 0 <= z < depth):
                continue
            if any(_overlap(rect, (x+a, z+c, x+r, z+b))
                   for _, rect in routes for a, _, c, r, _, b, *_ in parts):
                continue
            # apply stops consuming this iterator at the first accepted site.
            revised[index] = dict(cmd, x=x, z=z)
            yield x, z

    sites.apply(h, m, mask, limits, commands, offset=maps.residual(p), placements=placements)
    return revised


def _bill(rows):
    # RangeLayout::authored_water_cells counts full boxes before occlusion.
    return sum((u-x)*(v-y)*(w-z) for x, y, z, u, v, w, mat, *_ in rows if mat == 11)


def adapt(plan, layers, args):
    p, old, base, _, _ = layers
    original = maps.validate(plan, p)
    rivers = [i+1 for i, cmd in enumerate(original) if cmd["kind"] == "river"]
    number = rivers[0] if args.river is None and len(rivers) == 1 else args.river
    if number not in rivers:
        raise ValueError(f"Select --river by command number. Rivers: {rivers}")
    idx = number-1
    radii = [original[idx]["radius"]] if args.radius is None else args.radius
    if not 1 <= len(radii) <= 16 or any(not p["cell"] <= r <= 200 for r in radii):
        raise ValueError(f"Expected 1..16 radii between {p['cell']} and 200 dm")
    if not 0 <= args.reseat <= 700:
        raise ValueError("--reseat must be in 0..700 dm")
    if any(n is not None and n < 0 for n in (args.max_blocks, args.max_water)):
        raise ValueError("Budgets must be nonnegative")
    routes = _routes(p, args)
    failures = []
    for radius in dict.fromkeys(radii):
        cmds = list(original)
        cmds[idx] = dict(cmds[idx], bank="natural", radius=radius)
        try:
            if args.reseat and any(c["kind"] == "place" for c in cmds):
                cmds = _reseat(cmds, layers, args.reseat, routes)
            # Never reduce the engine's packing budgets during search. The
            # standard editor and world build must reproduce this exact plan.
            result = maps.wrap(p, cmds)
            patch, rows, _ = maps.compile_plan(result, *layers)
            water = _bill(rows)
            boxes = sum(row[6] == 11 for row in rows[len(old):])
            if (not boxes or args.max_water is not None and water > args.max_water
                    or args.max_blocks is not None and len(rows) > args.max_blocks):
                raise ValueError(f"Outside reserve: {water} total seed cells, {len(rows)} total blocks")
            heights = np.asarray(patch["heights"], np.int32).reshape(base.shape)
            depths = _clearance(p, heights, rows, routes)
        except ValueError as error:
            failures.append(f"{radius} dm: {error}")
            continue
        moved = [(i, c["x"]-a["x"], c["z"]-a["z"]) for i, (a, c) in
                 enumerate(zip(original, cmds, strict=True), 1) if a["kind"] == "place" and a != c]
        summary = (f"river={number} radius={radius} commands={len(cmds)} seedCells={water} "
                   f"newWaterBoxes={boxes} blocks={len(rows)} fordsDm={depths} moved(command,dx,dz)={moved}")
        return result, summary
    raise ValueError("No accepted radius. " + " | ".join(failures))
