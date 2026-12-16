"""Count possible contact graphs on the three rigid GLBs, independently of voxels.

Contacts are *potential* links. No game rules are changed. This experiment
measures the ambiguity of generating joints from a rest pose, not durability.
"""

import argparse
import hashlib
import json
from collections import Counter
from pathlib import Path

from fleet_mounts import Envelope
from mesh_to_studio import load_glb

ROOT = Path(__file__).resolve().parents[1]
FLEET = ROOT / "data/asset-studio/fleet"


def candidates(solids, max_gap):
    order = sorted(range(len(solids)), key=lambda i: (solids[i].lo[0], i))
    for k, i in enumerate(order):
        a = solids[i]
        for j in order[k + 1 :]:
            b = solids[j]
            if b.lo[0] > a.hi[0] + max_gap:
                break
            if all(a.lo[t] <= b.hi[t] + max_gap and b.lo[t] <= a.hi[t] + max_gap for t in (1, 2)):
                yield i, j


def components(nodes, edges):
    """Undirected connectivity, including isolated pieces and singletons."""
    roots = list(range(nodes))

    def root(k):
        while roots[k] != k:
            roots[k] = roots[roots[k]]
            k = roots[k]
        return k

    for a, b in edges:
        roots[root(b)] = root(a)
    return Counter(root(i) for i in range(nodes))


def graph(groups, edges):
    internal = [(i, j) for i, j in edges if groups[i] == groups[j]]
    crossed = {tuple(sorted((groups[i], groups[j]))) for i, j in edges if groups[i] != groups[j]}
    islands = components(len(groups), internal)
    return {
        "contacts": len(edges),
        "across_nodes": len(edges) - len(internal),
        "node_pairs": len(crossed),
        "components_in_nodes": len(islands),
        "independent_singletons": sum(size == 1 for size in islands.values()),
        "largest_in_node": max(islands.values()),
        "components_if_welded": len(components(len(groups), edges)),
    }


def joint_trials(nodes, movers, contacts):
    """Remove a single declared interface, not a single surface contact.
    Reference topology follows the three drive layouts in mesh_to_studio.
    Count geometry only, without assuming material strength or dynamics.
    """
    if nodes not in (2, 5, 13):
        raise ValueError("expected an articulated fleet layout")
    edges = Counter(
        tuple(sorted((movers[i], movers[j]))) for i, j in contacts if movers[i] != movers[j]
    )
    # The upper pivot lives in the root node, but it can separate too.
    declared = {(0, nodes)}
    for j in range(1, nodes):
        parent = j - 1 if nodes == 13 and (j - 1) % 3 else 0
        declared.add((parent, j))
    sizes = Counter(movers)
    failures = []
    for edge in sorted(declared):
        connected = {0}
        while True:
            expanded = connected.copy()
            for a, b in declared - {edge}:
                if a in connected or b in connected:
                    expanded.update((a, b))
            if expanded == connected:
                break
            connected = expanded
        detached = sorted(set(sizes) - connected)
        failures.append(
            {
                "link": edge,
                "contacts": edges[edge],
                "detached": detached,
                "solids": sum(sizes[i] for i in detached),
            }
        )
    return {
        "missing": sorted(declared - edges.keys()),
        "incidental": sorted(edges.keys() - declared),
        "single_breaks": failures,
    }


def measure(path):
    metadata = {}
    rig = load_glb(path, metadata)
    shapes, groups = [], []
    for group, pieces in enumerate(rig):
        for _, _, faces in pieces:
            groups.append(group)
            shapes.append(Envelope(faces))
    # The upper bearing shares the root node in GLB. The engine can move
    # it independently. Split the contact graph and check each side too.
    height = metadata["studio"]["bearing_mm"] / 1000
    movers = [
        len(rig) if g == 0 and s.lo[1] >= height - 1e-6 else g for s, g in zip(shapes, groups)
    ]
    crossing = sum(
        s.lo[1] + 1e-6 < height < s.hi[1] - 1e-6 for s, g in zip(shapes, groups) if g == 0
    )
    levels = (0.01, 2, 10)  # millimetres. SAT axis tolerance, not Euclidean distance
    layers = {gap: [] for gap in levels}
    for i, j in candidates(shapes, max(levels) / 1000):
        for k, gap in enumerate(levels):
            if shapes[i].touches(shapes[j], eps=gap / 1000):
                for other in levels[k:]:
                    layers[other].append((i, j))
                break
    return {
        "source_sha256": hashlib.sha256(path.read_bytes()).hexdigest(),
        "nodes": len(rig),
        "solids": len(shapes),
        "moving_groups": len(set(movers)),
        "crossing_bearing": crossing,
        "separate_bearing": graph(movers, layers[levels[0]]),
        "joints": joint_trials(len(rig), movers, layers[levels[0]]),
        "per_node": [len(pieces) for pieces in rig],
        "sat_mm": {str(gap): graph(groups, edges) for gap, edges in layers.items()},
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    report = {}
    for kind in ("meridian", "iris", "fumarole"):
        report[kind] = measure(FLEET / kind / "model.glb")
        print(kind, report[kind]["separate_bearing"], flush=True)
    args.out.parent.mkdir(parents=True, exist_ok=True)
    args.out.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8", newline="\n")


if __name__ == "__main__":
    main()
