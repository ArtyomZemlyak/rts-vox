#!/usr/bin/env python3
"""Fit relative values of outcomes available from the same contact decision."""

import argparse
import json
from itertools import combinations
from pathlib import Path

import numpy as np

from train_contact_phase import BASE, FEATURE_SCALE, KINDS, evaluate, fit_device, load_states, summarize


def build_batches(states, folds):
    indices = []
    context = []
    expanded = []
    targets = []
    regret_targets = []
    case_weights = []
    for index, state in enumerate(states):
        if not state.options:
            continue
        width = len(next(iter(state.options.values()))[0])
        actions = {BASE: ([0] * width, 0, 0), **state.options}
        embeddings = []
        for action, (features, gain, _) in actions.items():
            features = np.array(features, dtype=float) / FEATURE_SCALE
            blocks = [features if action[0] == kind else np.zeros(width) for kind in range(len(KINDS))]
            embeddings.append((features, np.concatenate([features, *blocks]), gain))
        total_pairs = len(embeddings) * (len(embeddings) - 1) / 2
        for (x, x_split, gain), (y, y_split, other_gain) in combinations(embeddings, 2):
            indices.append(index)
            context.append(x - y)
            expanded.append(x_split - y_split)
            targets.append(gain - other_gain)
            regret_targets.append(gain - other_gain + .75 * (min(gain, 0) - min(other_gain, 0)))
            case_weights.append(1 / total_pairs)
    x = np.asarray(context)
    split = np.asarray(expanded)
    width = x.shape[1]
    w = np.array([mask[indices] * case_weights for mask in folds.values()])
    return (
        (x, w, np.array(targets), np.eye(width) * .75),
        (split, np.concatenate((w, w)), np.repeat([targets, regret_targets], len(w), axis=0),
         np.diag(np.repeat([.75, 2.5, 2.5, 2.5], width))),
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--benchmark-cuda", action="store_true")
    parser.add_argument("indices", type=Path, nargs="+")
    args = parser.parse_args()
    states = load_states(args.indices)
    folds = {"full": np.ones(len(states), dtype=bool)}
    for split in ("family", "cohort"):
        values = np.array([getattr(state, split) for state in states])
        if len(set(values)) > 1:
            folds.update({f"{split}/{value}": values != value for value in sorted(set(values))})
    batches = build_batches(states, folds)
    models, timing = fit_device(batches, len(folds), args.benchmark_cuda)
    predictions = evaluate(states, models, folds)
    summary = {name: {fold: summarize(rows) for fold, rows in by_fold.items()}
               for name, by_fold in predictions.items()}
    args.out.mkdir(parents=True, exist_ok=True)
    for name, by_fold in models.items():
        assert all(abs(w) <= 1_000_000 for w in by_fold[0])
        (args.out / f"{name}.txt").write_text(",".join(map(str, by_fold[0])), encoding="ascii")
    report = dict(states=len(states), pairs=len(batches[0][0]), models=summary, timing=timing)
    (args.out / "fit-index.json").write_text(json.dumps(dict(**report, predictions=predictions), indent=2), encoding="utf-8")
    print(json.dumps(report), flush=True)


if __name__ == "__main__":
    main()
