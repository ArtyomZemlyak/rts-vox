"""Measure real second arms, their survival and occupied area in a native recording.

Usage: python scripts/mycelium-arms.py <recording>/10 [more recordings ...]
No renderer, no synthetic geometry. The snapshot key includes the incarnation
of a slot, so a new branch cannot inherit an earlier one's survival time.
"""
import argparse
import csv
import math
from collections import defaultdict
from itertools import groupby
from pathlib import Path


def rows(recording, name):
    with (recording / (name + ".csv")).open(encoding="utf-8") as stream:
        entries = csv.reader(stream)
        next(entries)
        for row in entries:
            yield tuple(map(int, row))


def observe(nodes, births, tick):
    children = defaultdict(list)
    for i, (_, _, _, alive, linked, parent, _) in nodes.items():
        if alive and linked and parent >= 0:
            children[parent].append(i)
    root = nodes[0]
    order = [0] if root[4] else []
    for i in order:
        order.extend(children[i])
    if len(order) != sum(n[4] for n in nodes.values()):
        raise ValueError(f"invalid parents at {tick}")
    longest = {}
    deep = set()
    forks = set()
    nested = long = radial = 0
    cells = set()
    for i in reversed(order):
        point = nodes[i][:3]
        x, _, z = point
        cells.add((x // 20, z // 20))
        legs = sorted(
            (longest[j] + math.dist(point, nodes[j][:3]) for j in children[i]),
            reverse=True,
        )
        longest[i] = legs[0] if legs else 0
        child_fork = any(j in deep for j in children[i])
        if child_fork:
            deep.add(i)
        if math.hypot(x-root[0], z-root[2]) < 100:
            continue
        radial += births[i] > tick - 20
        if len(legs) < 2 or legs[1] < 20:
            continue
        forks.add((i, births[i]))
        deep.add(i)
        nested += child_fork
        long += legs[1] >= 40
    return forks, long, nested, radial, len(cells)


def summarize(recording, samples, delay):
    requests = sorted(set(samples) | {t + delay for t in samples})
    states = {}
    nodes = {}
    births = {}
    cursor = 0
    end = max(row[0] for row in rows(recording, "ticks"))
    for t, changes in groupby(rows(recording, "nodes"), lambda row: row[0]):
        while cursor < len(requests) and requests[cursor] < t:
            at = requests[cursor]
            states[at] = observe(nodes, births, at)
            cursor += 1
        if cursor == len(requests):
            break
        for _, i, *p in changes:
            prev = nodes.get(i)
            if p[3] and (not prev or not prev[3] or prev[:3] != p[:3]):
                births[i] = t
            nodes[i] = p
    for at in requests[cursor:]:
        if at <= end:
            states[at] = observe(nodes, births, at)
    for t in samples:
        if t not in states:
            continue
        arms, long, nested, recent, tiles = states[t]
        later = states.get(t + delay)
        kept = len(arms & later[0]) if later else None
        added = len(later[0] - arms) if later else None
        yield recording.parent.name, recording.name, t, len(arms), long, nested, recent, tiles, kept, added


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("recording", type=Path, nargs="+")
    parser.add_argument("--ticks", type=int, nargs="+", default=[122, 216, 320, 420, 600, 660, 720])
    parser.add_argument("--delay", type=int, default=60)
    args = parser.parse_args()
    if args.delay < 1 or min(args.ticks) < 0:
        parser.error("use nonnegative ticks and a positive survival interval")
    print("run,scene,tick,far_forks_2m,far_forks_4m,nested_far_forks,far_new_nodes_20ticks,tiles_2m,"
          f"forks_kept_after_{args.delay},new_forks_after_{args.delay}")
    for recording in args.recording:
        for sample in summarize(recording, sorted(set(args.ticks)), args.delay):
            print(",".join("" if x is None else str(x) for x in sample))


if __name__ == "__main__":
    main()
