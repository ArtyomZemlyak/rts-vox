"""Fit branch outcomes and forecast acceptance before allocating three RTS forecasts."""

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
conflict = import_module("score-contact-slate-conflict-labels-v1")
slate, swap, forecast, paired = conflict.slate, conflict.swap, conflict.forecast, conflict.paired
ASSETS = {**slate.ASSETS, "scorer": Path(__file__).resolve(), "conflict": Path(conflict.__file__).resolve(),
          "slate": Path(slate.__file__).resolve(), "previous_fit": conflict.ASSETS["fit"],
          "fitting": Path(forecast.shortlist.__file__).resolve(), "selection": Path(forecast.__file__).resolve()}
MODES = ("branch-value", "branch-portfolio")
HEADS = ("acceptance", "forecast-priority", "terminal-gain")
SCALE = swap.SCALE
UNIT = SCALE * forecast.phase.WEIGHT_SCALE
PROBABILITY_SCALE = 10_000
OUTPUT = "contact-branch-portfolio-index.json"


def build(battle, prior):
    free = slate.build_example(battle, prior)
    ordinary = tuple(sorted(forecast.cascade.ml_rank(battle.ordinary, prior, slate.LIMIT)))
    pool = set(ordinary)
    for candidate in free["alternatives"]:
        pool.update(candidate)
    features, targets = {}, {}
    base = paired.BASE
    for order in sorted(pool):
        if order[0] == 4:
            _, left, right = order
            vector = forecast.shortlist.pair_features(battle.ordinary[1, 0, left][0],
                                                       battle.ordinary[1, 0, right][0])
        else:
            vector = [*battle.ordinary[order][0], *([0] * swap.WIDTH)]
        features[order] = [SCALE, *(SCALE * (order[0] == kind) for kind in swap.KINDS), *vector]
        selected = forecast.select_action((order,), battle.short, battle.long) == order
        short_gain = battle.short[order][-1][-1] - battle.short[base][-1][-1]
        if short_gain >= forecast.trajectory.HEURISTIC_MARGIN:
            priority = 0.5 + min(short_gain, 180.0) / 360.0
        elif selected:
            long_gain = battle.long[order][-1][-1] - battle.long[base][-1][-1]
            priority = min(long_gain, 180.0) / 360.0
        else:
            priority = 0.0
        targets[order] = selected, priority, battle.points[order] - battle.points[base]
    return free, ordinary, features, targets


def fit(rows, folds):
    examples = [(i, features[order], targets[order], 1 / len(features))
                for i, (_, _, features, targets) in enumerate(rows) for order in features]
    positions, vectors, targets, mass = map(np.asarray, zip(*examples, strict=True))
    sample_weight = np.asarray(list(folds.values()))[:, positions] * mass
    inputs = vectors / SCALE
    penalty = np.diag([2] * (1 + len(swap.KINDS)) + [8] * swap.WIDTH + [16] * swap.WIDTH)
    accepted = targets[:, 0]
    # Acceptance uses all orders. Priority and outcome use orders the one-branch forecast can pick.
    batches = [(inputs, weights, targets[:, i], penalty)
               for i, weights in enumerate((sample_weight, sample_weight * accepted, sample_weight * accepted))]
    weights, timing = forecast.shortlist.fit(batches, True)
    timing.update(examples=len(examples), accepted=int(accepted.sum()))
    return list(zip(*weights, strict=True)), timing


def portfolio_scores(candidates, features, weights):
    results = {}
    for order, vector in features.items():
        acceptance, priority, gain = [sum(x * w for x, w in zip(vector, head, strict=True)) for head in weights]
        probability = min(UNIT, max(0, acceptance)) * PROBABILITY_SCALE // UNIT
        results[order] = probability, priority, gain
    for orders in candidates:
        remaining, expected = PROBABILITY_SCALE, 0
        for order in sorted(orders, key=lambda a: (-results[a][1], a)):
            probability, _, gain = results[order]
            used = remaining * probability // PROBABILITY_SCALE
            expected += used * gain
            remaining -= used
        yield orders, sum(results[order][2] for order in orders), expected


def score(row, weights, original, refit):
    example, ordinary, features, _ = row
    state = example["battle"]
    options = dict(example["alternatives"])
    options[ordinary] = [], example["standard"]
    free = conflict.rank_model(example, original, ordinary)
    totals = list(portfolio_scores(options, features, weights))
    choices = {"ridge-slate": free, "ridge-refit": conflict.rank_model(example, refit, ordinary)}
    for i, name in enumerate(MODES, 1):
        choices[name] = min(totals, key=lambda row: (-row[i], row[0] != ordinary, row[0]))[0]
    points = {"fixed-three": example["fixed"][1], "ordinary-three": example["standard"][1]}
    points.update({name: options[orders][1][1] for name, orders in choices.items()})
    return dict(family=state.family, seed=state.seed, deployment=state.deployment, opponent=state.opponent,
                side=state.side, policies=points, choices=choices, oracle=max(row[1][1] for row in options.values()))


def report(rows):
    result = swap.with_strata(rows)
    for name in MODES:
        summary = result["policies"][name]
        summary["gains_over_frozen"] = sum(row["policies"][name] > row["policies"]["ridge-slate"] for row in rows)
        summary["losses_to_frozen"] = sum(row["policies"][name] < row["policies"]["ridge-slate"] for row in rows)
        summary["gains_over_refit"] = sum(row["policies"][name] > row["policies"]["ridge-refit"] for row in rows)
        summary["losses_to_refit"] = sum(row["policies"][name] < row["policies"]["ridge-refit"] for row in rows)
        summary["different_slates"] = sum(row["choices"][name] != row["choices"]["ridge-slate"] for row in rows)
    return result


def main():
    frozen = json.loads(Path(sys.argv[1]).read_bytes())
    if frozen != {key: paired.digest(path) for key, path in ASSETS.items()}:
        raise ValueError("Frozen branch portfolio assets differ from the request")
    prior = list(map(int, ASSETS["prior"].read_text(encoding="ascii").strip().split(",")))
    training, difficult = swap.read_battles()
    rows = [build(state, prior) for state in training]
    folds = forecast.trajectory.fitting_folds(training)
    groups = np.asarray([state.seed % 4 for state in training])
    folds.update({f"seed-group/{group}": groups != group for group in sorted(set(groups))})
    fitted, timing = fit(rows, folds)
    refitted, control_timing = swap.ridge([row[0] for row in rows], folds)
    previous = json.loads(ASSETS["previous_fit"].read_bytes())["weights"]["ridge-slate"]
    if refitted[0] != previous:
        raise ValueError("Full-data ridge refit does not match the previous frozen weights")
    results = {}
    for (fold, mask), weights, refit in zip(folds.items(), fitted, refitted, strict=True):
        split, _, label = fold.partition("/")
        if label:
            results.setdefault(split, []).extend(score(row, weights, previous, refit)
                                                for row, seen in zip(rows, mask, strict=True) if not seen)
    results["difficult"] = [score(build(state, prior), fitted[0], previous, refitted[0]) for state in difficult]
    reports = {split: report(selected) for split, selected in results.items()}
    # The frozen model has seen the training folds. Compare it on the separate map corpus.
    if reports["difficult"]["policies"]["ridge-slate"]["points"] != 29 / 48:
        raise ValueError("Frozen difficult-map baseline changed")
    record = dict(assets=frozen, training=len(training), difficult=len(difficult), reports=reports,
                  weights=dict(zip(HEADS, fitted[0], strict=True)), timing=timing, control_timing=control_timing)
    Path(OUTPUT).write_text(json.dumps(record, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({"difficult_portfolio_points": reports["difficult"]["policies"]["branch-portfolio"]["points"],
                      "policies": {split: stats["policies"] for split, stats in reports.items()}, "timing": timing}),
          flush=True)


if __name__ == "__main__":
    main()
