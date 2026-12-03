"""Test reserving one fixed forecast while learning the other two RTS orders."""

import json
import os
import sys
from importlib import import_module
from pathlib import Path
from statistics import mean

if __name__ == "__main__":
    os.environ["OPENBLAS_NUM_THREADS"] = "2"
    os.environ["OMP_NUM_THREADS"] = "2"

import numpy as np


sys.path.insert(0, str(Path(__file__).resolve().parent))
slate = import_module("score-contact-slate-v1")
swap, forecast, paired = slate.swap, slate.forecast, slate.paired
ASSETS = {**slate.ASSETS, "scorer": Path(__file__).resolve(), "slate": Path(slate.__file__).resolve(),
          "previous_fit": swap.audit.LAB / "runs/rts-vox-contact-slate-v1/nodes/node_0/contact-slate-index.json"}
WIDTH = 6 + 2 * swap.WIDTH


def build(battle, prior):
    free = slate.build_example(battle, prior)
    if not free["alternatives"]:
        return free, free, free
    leader = forecast.cascade.ml_rank(battle.ordinary, prior, 3)
    anchor = forecast.cascade.fixed_rank(battle.ordinary, 1)[0]
    fallback = tuple(sorted([anchor, *[action for action in leader if action != anchor][:2]]))
    template = free["alternatives"].get(fallback, ([0] * WIDTH, free["standard"]))
    original = {key: value for key, value in free["alternatives"].items() if anchor in key and key != fallback}
    filtered = dict(free, standard=template[1], alternatives=original)
    learned = {}
    for key, (features, outcome) in original.items():
        learned[key] = ([swap.SCALE, *(value - baseline for value, baseline in
                                     zip(features[1:], template[0][1:], strict=True))], outcome)
    return free, filtered, dict(filtered, alternatives=learned)


def points(example, weights):
    options = example["alternatives"]

    def rank(key):
        return -sum(input * weight for input, weight in zip(options[key][0], weights, strict=True)), key

    choice = min(options, key=rank, default=None)
    return options[choice][1][1] if choice is not None and rank(choice)[0] < 0 else example["standard"][1]


def evaluate(row, original, learned):
    free, forced, fitted = row
    battle = free["battle"]
    return dict(family=battle.family, seed=battle.seed, deployment=battle.deployment, opponent=battle.opponent,
                side=battle.side, policies={"fixed-three": free["fixed"][1], "ordinary-three": free["standard"][1],
                                           "ridge-slate": points(free, original),
                                           "fixed-leader": forced["standard"][1],
                                           "fixed-leader-frozen": points(forced, original),
                                           "fixed-leader-learned": points(fitted, learned)},
                oracle=max([forced["standard"][1], *(outcome[1] for _, outcome in fitted["alternatives"].values())]))


def summarize(results):
    summary = swap.with_strata(results)
    for name, row in summary["policies"].items():
        row["over_ridge"] = sum(state["policies"][name] > state["policies"]["ridge-slate"] for state in results)
        row["under_ridge"] = sum(state["policies"][name] < state["policies"]["ridge-slate"] for state in results)
    summary["ridge_points"] = mean(row["policies"]["ridge-slate"] for row in results)
    return summary


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: paired.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Fixed-leader assets differ from the frozen request")
    prior = list(map(int, ASSETS["prior"].read_text(encoding="ascii").strip().split(",")))
    trained, held = swap.read_battles()
    rows = [build(state, prior) for state in trained]
    folds = forecast.trajectory.fitting_folds(trained)
    groups = np.asarray([state.seed % 4 for state in trained])
    folds.update({f"seed-group/{group}": groups != group for group in sorted(set(groups))})
    a, timing_base = swap.ridge([row[0] for row in rows], folds)
    b, timing_anchor = swap.ridge([row[2] for row in rows], folds)
    previous = json.loads(ASSETS["previous_fit"].read_bytes())
    if a[0] != previous["weights"]["ridge-slate"]:
        raise ValueError("The unrestricted model no longer matches the frozen slate control")
    results = {}
    for (fold, mask), left, right in zip(folds.items(), a, b, strict=True):
        split, _, label = fold.partition("/")
        if label:
            results.setdefault(split, []).extend(evaluate(row, left, right)
                                                 for row, seen in zip(rows, mask, strict=True) if not seen)
    results["difficult"] = [evaluate(build(state, prior), a[0], b[0]) for state in held]
    reports = {split: summarize(selected) for split, selected in results.items()}
    index = dict(assets=frozen, training=len(trained), difficult=len(held), reports=reports,
                 weights=b[0], timing={"baseline": timing_base, "fixed-leader": timing_anchor})
    Path("contact-slate-anchor-index.json").write_text(json.dumps(index, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({"anchor_points": reports["seed-group"]["policies"]["fixed-leader-learned"]["points"],
                      "reports": {split: entry["policies"] for split, entry in reports.items()}}), flush=True)


if __name__ == "__main__":
    main()
