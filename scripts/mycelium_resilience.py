"""Measure alternate paths in a native foraging or contact recording.

python scripts/mycelium_resilience.py out/terrace/10 --start 240 --stop 720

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


def sample(nodes, masks, crossings):
    # nodes is the current connected component, in decimetres. Intersections
    # of two lines in a 2D projection are never interpreted as links.
    edges = {i: [] for i in nodes}
    carriers = set()
    regions = {}
    scouts = [set() for _ in BANDS]
    occupied = [set() for _ in BANDS]
    tips = [0] * len(BANDS)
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
        else:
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
    return result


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


def snapshots(folder, start, stop, step):
    nodes, masks, lateral = {}, {}, set()
    change = stream(folder, "nodes", "tick id x y z live connected parent strength")
    strand = stream(folder, "strands", "tick id mask band")
    links = stream(folder, "crosslinks", "tick a b present")
    a, b, c = next(change, None), next(strand, None), next(links, None)
    clock = stream(folder, "ticks",
                   "tick nodes live connected sources mined carried delivered lost stock contacts damage changes")
    for expected, (t, _, _, connected, *_) in enumerate(clock):
        if t != expected:
            raise ValueError(f"missing tick {expected}")
        if stop is not None and t > stop:
            return
        if t < start or (t - start) % step:
            continue
        while a and a[0] <= t:
            _, i, x, y, z, live, linked, parent, _ = a
            if live and linked:
                nodes[i] = x, y, z, parent
            else:
                nodes.pop(i, None)
            a = next(change, None)
        while b and b[0] <= t:
            _, i, mask, _ = b
            masks[i] = mask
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
        yield dict(tick=t, connected=connected, **sample(nodes, masks, lateral))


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
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("recordings", type=Path, nargs="+")
    parser.add_argument("--start", type=int, default=240)
    parser.add_argument("--stop", type=int)
    parser.add_argument("--step", type=int, default=60)
    parser.add_argument("--json", action="store_true")
    args = parser.parse_args()
    if args.start < 0 or args.step <= 0 or (args.stop is not None and args.stop < args.start):
        parser.error("expected 0 <= start <= stop and step > 0")
    reports = []
    for folder in args.recordings:
        frames = list(snapshots(folder, args.start, args.stop, args.step))
        reports.append(dict(recording=str(folder), summary=summarize(frames), frames=frames))
    if args.json:
        print(json.dumps(reports, ensure_ascii=False))
        return
    for report in reports:
        frames = report["frames"]
        peak = max(frames, key=lambda f: f["loss"])
        print(f"{report['recording']} t{frames[0]['tick']}..{frames[-1]['tick']}"
              f" samples={len(frames)} worst={peak['loss']} at t{peak['tick']} {peak['cut_dm']}")
        for name, row in report["summary"].items():
            pct = "n/a" if row["safe_pct"] is None else f"{row['safe_pct']:.1f}%"
            print(f"  {name:6} search={row['mean_search']:.1f} tips={row['mean_tips']:.1f}"
                  f" safe={row['safe']}/{row['cuts']} ({pct})")


if __name__ == "__main__":
    main()
