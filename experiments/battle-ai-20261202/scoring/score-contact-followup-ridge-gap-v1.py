"""Attribute Ridge headroom to missing legal orders and shortlist replacements."""

import json
import sys
from importlib import import_module
from itertools import combinations
from pathlib import Path
from statistics import mean

sys.path.insert(0, str(Path(__file__).resolve().parent))
ridge = import_module("score-contact-followup-ridge-menu-v1")
BASE, long, extension = ridge.BASE, ridge.long, ridge.extension
SOURCE = ridge.LAB / "runs/rts-vox-followup-ridge-menu-v1/nodes/node_0" / ridge.OUTPUT
ASSETS = {"scorer": Path(__file__).resolve(), "source": SOURCE, "reader": Path(ridge.__file__).resolve(),
          "selection": ridge.ASSETS["selection"], "gate": ridge.ASSETS["gate"]}
OUTPUT = "contact-followup-ridge-gap-index.json"
TYPES = {0: "target", 1: "route", 2: "joint", 4: "pair"}


def audit(state, table):
    root, routes = ridge.decode(table)
    points = {key: int(row["win"]) for key, row in table.items()}
    fixed = tuple(map(tuple, state["fixed"]))
    fixed_set = set(fixed)
    action, _, _ = ridge.choose(root, routes, fixed)
    baseline = points[action]
    assert baseline == state["baseline"] and action == tuple(state["action"])
    trials = []
    for slate in combinations(sorted(routes), len(fixed)):
        chosen, work, final = ridge.choose(root, routes, slate)
        if points[chosen] > baseline:
            added = tuple(a for a in slate if a not in fixed_set)
            trials.append(dict(slate=slate, added=added, finalists=final, action=chosen,
                               outcome=points[chosen], ticks=sum(work[:3])))
    within_budget = max([baseline, *(r["outcome"] for r in trials)])
    top = min(trials, key=lambda a: (-a["outcome"], len(a["added"]), a["ticks"], a["slate"]), default=None)
    if top is not None:
        key = top["action"]
        top["margins_80_160_320"] = [extension.margin(root, routes[key], i) for i in (1, 2, 3)] if key != BASE else None
    bounds = {
        "fixed": baseline,
        "retain_two_fixed": max([baseline, *(t["outcome"] for t in trials if set(fixed[:2]).issubset(t["slate"]))]),
        "one_replacement": max([baseline, *(t["outcome"] for t in trials if len(t["added"]) == 1)]),
        "all_slates_same_size": within_budget,
        "all_orders": max(points.values()),
    }
    return dict(side=state["side"], baseline=action, fixed=fixed, bounds=bounds, optimal=top,
                improving_slates=len(trials), outside_orders=len(routes) - len(fixed),
                winning_action_types=sorted({TYPES[t["action"][0]] for t in trials if t["action"] != BASE}))


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: long.paired.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen Ridge attribution inputs differ from the request")
    data = json.loads(SOURCE.read_bytes())
    results = []
    for case in data["cases"]:
        rows = long.read_verified(SOURCE.parent / case["table"], case["sha256"])
        for state in case["states"]:
            results.append(dict(**{k: case[k] for k in ridge.phases.KEYS}, **audit(state, rows[state["side"]])))
    points = {name: mean((r["bounds"][name] + 1) / 2 for r in results) for name in results[0]["bounds"]}
    gains = [r for r in results if r["optimal"] is not None]
    output = dict(assets=frozen, games=len(results), points=points, improving_games=len(gains),
                  improving_starts=len({r["seed"] for r in gains}), cases=results)
    Path(OUTPUT).write_text(json.dumps(output, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({"objective": points["all_slates_same_size"], "points": points, "improving_games": len(gains)}), flush=True)


if __name__ == "__main__":
    main()
