"""Measure alternate paths in a native foraging or contact recording.

python scripts/mycelium_resilience.py out/terrace/10 --start 240 --stop 720
python scripts/mycelium_resilience.py out/terrace/10 --extent --start 40 --stop 200 --step 40

Extent counts overlapping 2x2 blocks of 2 m tiles in each radial band.
Every tile needs a connected scout (even if shared with a carrier). Fresh
blocks require such a birth in each tile over (tick-40, tick]. A far block
also clears the eight neighbouring tiles and the tile of every reinforced
channel (band >= 2), including channels just across a radial boundary.
These are projected footprints, never evidence of a physical connection.

Replay delta streams without changing the world. A cut removes a single live
node and its incident links. The loss excludes the removed node, detached
tissue and scouts. A sheltered channel can still be severed by a wider blast.
"""
from __future__ import annotations

import argparse
import csv
import json
from pathlib import Path

SCOUT = 8
FRONT = 1
BANDS = ("inner", "middle", "outer")
EXTENT = ("blocks", "fresh_blocks", "far_fresh_blocks")


def severance(edges, carriers):
    """Loss for each single cut in an undirected graph rooted at zero.

    Each child subtree whose lowest back edge stops at its parent or below
    will lose the root on removal of that parent. Walk the graph once, with
    an explicit stack because a winding branch can be 16,384 nodes long.
    """
    if 0 not in edges:
        if edges:
            raise ValueError("connected nodes without a root")
        return {}
    order = {0: 0}
    low = {0: 0}
    material = {0: 0}
    losses = dict.fromkeys(edges, 0)
    stack = [(0, None, iter(edges[0]))]
    while stack:
        node, parent, neighbours = stack[-1]
        child = next(neighbours, None)
        if child is None:
            stack.pop()
            if parent is not None:
                if low[node] >= order[parent]:
                    losses[parent] += material[node]
                material[parent] += material[node]
                low[parent] = min(low[parent], low[node])
        elif child not in order:
            order[child] = low[child] = len(order)
            material[child] = int(child in carriers)
            stack.append((child, node, iter(edges[child])))
        elif child != parent:
            low[node] = min(low[node], order[child])
    if len(order) != len(edges):
        raise ValueError("recorded root component is disconnected")
    return losses


def blocks(tiles):
    return sum((x+1, z) in tiles and (x, z+1) in tiles and (x+1, z+1) in tiles
               for x, z in tiles)


def sample(nodes, masks, crossings, *, births=None, tick=0, bands=None):
    # nodes is the current connected component, in decimetres. Intersections
    # of two lines in a 2D projection are never interpreted as links.
    edges = {i: [] for i in nodes}
    carriers = set()
    regions = {}
    scouts = [set() for _ in BANDS]
    occupied = [set() for _ in BANDS]
    tips = [0] * len(BANDS)
    if births is not None:
        fresh = [set() for _ in BANDS]
        trunks = set()
    if nodes and (0 not in nodes or nodes[0][3] != -1):
        raise ValueError("invalid root")
    x0, _, z0, _ = nodes.get(0, (0, 0, 0, -1))
    for i, (x, _, z, parent) in nodes.items():
        if i:
            if parent not in nodes or parent == i:
                raise ValueError(f"missing parent of {i}")
            edges[i].append(parent)
            edges[parent].append(i)
        radius2 = (x - x0)**2 + (z - z0)**2
        band = int(radius2 >= 100**2) + int(radius2 >= 400**2)
        regions[i] = band
        square = (x - x0) // 20, (z - z0) // 20
        mask = masks[i]
        tips[band] += bool(mask & FRONT)
        if mask & SCOUT:
            scouts[band].add(square)
            if births is not None and births[i][1] > tick - 40:
                fresh[band].add(square)
        else:
            if births is not None and bands[i] >= 2:
                trunks.add(square)
            occupied[band].add(square)
            carriers.add(i)
    for i, j in crossings:
        if i not in nodes and j not in nodes:
            continue
        if (i not in nodes or j not in nodes or i == j
                or nodes[i][3] == j or nodes[j][3] == i):
            raise ValueError(f"invalid lateral edge {i}, {j}")
        edges[i].append(j)
        edges[j].append(i)
    lost = severance(edges, carriers)
    # Only transport segments feeding another transport segment. Neither
    # terminal pick-ups nor the root itself
    # should inflate the percentage of harmless cuts.
    cuts = {nodes[i][3] for i in carriers if i and nodes[i][3] in carriers}
    cuts.discard(0)
    safe = [0] * len(BANDS)
    total = [0] * len(BANDS)
    for i in cuts:
        band = regions[i]
        safe[band] += lost[i] == 0
        total[band] += 1
    worst = max(cuts, key=lambda i: (lost[i], -i), default=None)
    result = {"loss": lost[worst] if worst is not None else 0,
              "cut_dm": list(nodes[worst][:3]) if worst is not None and lost[worst] else None}
    for k, name in enumerate(BANDS):
        result[name] = dict(search=len(scouts[k] - occupied[k]), tips=tips[k],
                            safe=safe[k], through=total[k])
    if births is not None:
        halo = {(x+dx, z+dz) for x, z in trunks for dx in (-1, 0, 1) for dz in (-1, 0, 1)}
        for k, name in enumerate(BANDS):
            result[name].update(blocks=blocks(scouts[k]), fresh_blocks=blocks(fresh[k]),
                                far_fresh_blocks=blocks(fresh[k] - halo))
    return result


# A second scale for the visible relationship of fine tissue to the trunk.
# Metre squares are centred on the root. Count a fed square only once and
# only when the nearby square is occupied by scouts alone. Projection to
# the playing plane measures coverage, never connectivity or reachability.
RING = tuple((dx, dz) for dx in range(-3, 4) for dz in range(-3, 4)
             if 1.5**2 <= dx * dx + dz * dz <= 3**2)


def surroundings(nodes, masks, bands):
    x0, _, z0, _ = nodes.get(0, (0, 0, 0, -1))
    thin, other, thick = set(), set(), set()
    for i, (x, _, z, _) in nodes.items():
        cell = (x - x0 + 5) // 10, (z - z0 + 5) // 10
        if masks[i] & SCOUT:
            thin.add(cell)
        else:
            other.add(cell)
            # Same traffic threshold as mycelium/graph.rs and canopy.csv.
            if bands[i] >= 2:
                thick.add(cell)
    thin -= other
    totals = {region: dict(nearby=0, channel=0) for region in BANDS}
    for x, z in thick:
        r2 = x*x + z*z
        group = totals[BANDS[int(r2 >= 100) + int(r2 >= 1600)]]
        group["channel"] += 1
        group["nearby"] += any((x+dx, z+dz) in thin for dx, dz in RING)
    return totals


def stream(folder, name, heading):
    with (folder / (name + ".csv")).open("r", encoding="utf-8-sig", newline="") as handle:
        rows = csv.reader(handle)
        if next(rows, []) != heading.split():
            raise ValueError(f"wrong header for {name}.csv")
        last = -1
        for row in rows:
            values = tuple(map(int, row))
            if values[0] < last:
                raise ValueError(f"nonmonotonic tick in {name}.csv")
            last = values[0]
            yield values


TICKS = "tick nodes live connected sources mined carried delivered lost stock contacts damage changes"


def detachment(folder, start, stop):
    """Check every tick including those between expensive graph samples."""
    count = peak = total = 0
    first = None
    for expected, (t, _, live, connected, *_) in enumerate(stream(folder, "ticks", TICKS)):
        if stop is not None and t > stop:
            break
        if expected != t or not 0 <= connected <= live:
            raise ValueError(f"invalid colony census at {expected}")
        if t >= start:
            isolated = live - connected
            count += 1
            total += isolated
            if isolated > peak:
                peak, first = isolated, t
    return dict(ticks=count, peak=peak, first_peak=first, node_ticks=total)


def snapshots(folder, start, stop, step, *, extent=False):
    births = {} if extent else None
    growth = (stream(folder, "growth", "tick id x y z parent r g b")
              if extent and (folder / "growth.csv").exists() else None)
    event = next(growth, None) if growth is not None else None
    nodes, masks, bands, lateral = {}, {}, {}, set()
    change = stream(folder, "nodes", "tick id x y z live connected parent strength")
    strand = stream(folder, "strands", "tick id mask band")
    links = stream(folder, "crosslinks", "tick a b present")
    a, b, c = next(change, None), next(strand, None), next(links, None)
    clock = stream(folder, "ticks", TICKS)
    for expected, (t, _, _, connected, *_) in enumerate(clock):
        if t != expected:
            raise ValueError(f"missing tick {expected}")
        if stop is not None and t > stop:
            return
        while a and a[0] <= t:
            when, i, x, y, z, live, linked, parent, _ = a
            if extent:
                # Same birth predicate as mycelium-basins.rs. Keep detached
                # living slots so reattachment alone never resets their age.
                if not live:
                    births.pop(i, None)
                elif i not in births or births[i][0] != (x, y, z):
                    if growth is not None:
                        if not event or event[:6] != (when, i, x, y, z, parent):
                            raise ValueError(f"growth mismatch for slot {i} at tick {when}")
                        event = next(growth, None)
                    births[i] = ((x, y, z), when)
            if live and linked:
                nodes[i] = x, y, z, parent
            else:
                nodes.pop(i, None)
            a = next(change, None)
        while b and b[0] <= t:
            _, i, mask, traffic = b
            masks[i], bands[i] = mask, traffic
            b = next(strand, None)
        while c and c[0] <= t:
            _, i, j, live = c
            edge = min(i, j), max(i, j)
            if live not in (0, 1) or bool(live) == (edge in lateral):
                raise ValueError(f"invalid crossing change at {c[0]}")
            if live:
                lateral.add(edge)
            else:
                lateral.remove(edge)
            c = next(links, None)
        if len(nodes) != connected:
            raise ValueError(f"node count differs from tick {t}")
        if event and event[0] <= t:
            raise ValueError(f"unexpected growth at tick {event[0]}")
        if t < start or (t - start) % step:
            continue
        frame = sample(nodes, masks, lateral, births=births, tick=t, bands=bands)
        for region, counts in surroundings(nodes, masks, bands).items():
            frame[region].update(counts)
        yield dict(tick=t, connected=connected, **frame)


def summarize(frames):
    if not frames:
        raise ValueError("no recorded ticks in the requested interval")
    result = {}
    for region in BANDS:
        count = len(frames)
        sums = {k: sum(f[region][k] for f in frames)
                for k in ("search", "tips", "safe", "through")}
        total = sums["through"]
        result[region] = dict(
            mean_search=sums["search"] / count, mean_tips=sums["tips"] / count,
            cuts=total, safe=sums["safe"],
            safe_pct=100 * sums["safe"] / total if total else None)
        if "blocks" in frames[0][region]:
            for key in EXTENT:
                result[region]["mean_" + key] = sum(f[region][key] for f in frames) / count
        if "channel" in frames[0][region]:
            fed = sum(f[region]["channel"] for f in frames)
            nearby = sum(f[region]["nearby"] for f in frames)
            result[region].update(channel=fed, nearby=nearby,
                                  nearby_pct=100 * nearby / fed if fed else None)
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("recordings", type=Path, nargs="+")
    parser.add_argument("--start", type=int, default=240)
    parser.add_argument("--stop", type=int)
    parser.add_argument("--step", type=int, default=60)
    parser.add_argument("--extent", action="store_true",
                        help="also count 2x2 scout blocks, fresh blocks and fresh blocks away from trunks")
    parser.add_argument("--json", action="store_true")
    args = parser.parse_args()
    if args.start < 0 or args.step <= 0 or (args.stop is not None and args.stop < args.start):
        parser.error("expected 0 <= start <= stop and step > 0")
    reports = []
    for folder in args.recordings:
        frames = list(snapshots(folder, args.start, args.stop, args.step, extent=args.extent))
        reports.append(dict(recording=str(folder), summary=summarize(frames), frames=frames,
                            detached=detachment(folder, args.start, args.stop)))
    if args.json:
        print(json.dumps(reports, ensure_ascii=False))
        return
    for report in reports:
        frames = report["frames"]
        peak = max(frames, key=lambda f: f["loss"])
        print(f"{report['recording']} t{frames[0]['tick']}..{frames[-1]['tick']}"
              f" samples={len(frames)} worst={peak['loss']} at t{peak['tick']} {peak['cut_dm']}")
        drops = report["detached"]
        print(f"  detached peak={drops['peak']} t={drops['first_peak']} "
              f"node_ticks={drops['node_ticks']} over {drops['ticks']} ticks")
        for name, row in report["summary"].items():
            pct = "n/a" if row["safe_pct"] is None else f"{row['safe_pct']:.1f}%"
            near = "n/a" if row["nearby_pct"] is None else f"{row['nearby_pct']:.1f}%"
            extra = "".join(f" {k}={row['mean_' + k]:.1f}" for k in EXTENT) if args.extent else ""
            print(f"  {name:6} search={row['mean_search']:.1f} tips={row['mean_tips']:.1f}"
                  f" safe={row['safe']}/{row['cuts']} ({pct})"
                  f" nearby={row['nearby']}/{row['channel']} ({near}){extra}")


if __name__ == "__main__":
    main()
