#!/usr/bin/env python3
"""Measure transfer of a shared candidate descriptor on paired opening labels."""

import argparse
import csv
import json
import math
from collections import Counter
from pathlib import Path
from statistics import mean

import numpy as np

from train_battle_meta_opening import OPENING_INPUTS, QUANTIZATION, load_tables, scenario_group


CANDIDATE_SCALES = np.array([1, 4, 1024, 16, 4, 4, 4, 4])


def load_descriptors(paths, expected):
    descriptors = {}
    for path in paths:
        with path.open(newline="", encoding="utf-8") as file:
            for row in csv.DictReader(file, delimiter="\t"):
                key = row["arena"], row["side"], int(row["action"])
                values = json.loads(row["candidate_features"])
                if (key in descriptors or key not in expected or int(row["tick"]) != 0
                        or len(values) != len(CANDIDATE_SCALES)
                        or any(type(v) is not int or v < 0 for v in values) or values[0] not in (0, 1)):
                    raise ValueError(f"Invalid candidate descriptor for {key} in {path}")
                descriptors[key] = values
    if descriptors.keys() != expected:
        raise ValueError("Candidate descriptors do not cover the labeled states and actions")
    return descriptors


def design_matrix(states, keys, descriptors, actions):
    context = np.array([states[key][0] for key in keys], dtype=float) / 127
    context = np.column_stack((context, np.ones(len(keys))))
    action_context = np.einsum("ab,sc->sabc", np.eye(actions), context)
    base = action_context.reshape(len(keys), actions, actions * (OPENING_INPUTS + 1))
    proposal = np.array([[descriptors[(*key, action)] for action in range(actions)] for key in keys])
    proposal = np.clip(proposal / CANDIDATE_SCALES, 0, 1)
    # Distance, current reach on both sides, and blocked lanes are known at selection time.
    local = np.einsum("sap,sq->sapq", proposal, context[:, [10, 8, 9, 20]])
    full = np.concatenate((base, proposal, local.reshape(len(keys), actions, -1)), axis=2)
    return base, full


def fitted_predictions(matrix, targets, weights, train, test, regularization):
    shape = matrix.shape[-1]
    x = matrix[train].reshape(-1, shape)
    y = targets[train].ravel()
    row_weights = np.repeat(weights, matrix.shape[1])
    transposed = x.T * row_weights
    beta = np.linalg.solve(transposed @ x + regularization * np.eye(shape), transposed @ y)
    return matrix[test] @ beta


def evaluate(states, keys, matrix, targets, folds, regularization, reference):
    buckets = [(scenario_group(arena, "family"), arena.split("_", 1)[0]) for arena, _ in keys]
    rows = []
    for held in folds:
        test = np.flatnonzero(held)
        train = np.flatnonzero(~held)
        subset = [buckets[index] for index in train]
        counts = Counter(subset)
        weights = np.array([1 / counts[bucket] for bucket in subset])
        scores = fitted_predictions(matrix, targets, weights, train, test, regularization)
        scores[:, reference] += 1 / QUANTIZATION
        for index, action in zip(test, scores.argmax(axis=1), strict=True):
            arena, side = keys[index]
            for opponent, outcomes in states[arena, side][1].items():
                rows.append(dict(arena=arena, side=side, opponent=opponent, action=int(action),
                                 win=outcomes[action][0], reference=outcomes[reference][0]))
    return dict(points=mean((row["win"] + 1) / 2 for row in rows),
                reference_points=mean((row["reference"] + 1) / 2 for row in rows),
                gains=sum(row["win"] > row["reference"] for row in rows),
                regressions=sum(row["win"] < row["reference"] for row in rows), rows=rows)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--actions", type=int, required=True)
    parser.add_argument("--reference", type=int, default=1)
    parser.add_argument("--regularization", type=float, default=.75)
    parser.add_argument("--descriptors", type=Path, action="append", required=True)
    parser.add_argument("--holdout-seed", action="append", default=[])
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("tables", metavar="opponent=table.tsv", nargs="+")
    args = parser.parse_args()
    if args.actions < 2 or not 0 <= args.reference < args.actions or not math.isfinite(args.regularization) or args.regularization <= 0:
        parser.error("Require at least two actions, a valid reference, and positive finite regularization")
    states = load_tables(args.tables, args.actions)
    keys = sorted(states)
    descriptors = load_descriptors(args.descriptors, {(*key, action) for key in keys for action in range(args.actions)})
    targets = np.array([[mean((outcomes[action][0] - outcomes[args.reference][0]) / 2
                              + .15 * math.tanh((outcomes[action][1] - outcomes[args.reference][1]) / 140)
                              for outcomes in states[key][1].values())
                         for action in range(args.actions)] for key in keys])
    matrices = design_matrix(states, keys, descriptors, args.actions)
    splits = {}
    for split in ("seed", "family"):
        tags = np.array([scenario_group(key[0], split) for key in keys])
        if len(set(tags)) > 1:
            splits[split] = [tags == group for group in sorted(set(tags))]
    if args.holdout_seed:
        seeds = [scenario_group(key[0], "seed") for key in keys]
        if not set(args.holdout_seed) < set(seeds):
            parser.error("The holdout seeds must be present and leave at least one training seed")
        splits["holdout"] = [np.isin(seeds, args.holdout_seed)]
    result = {split: {name: evaluate(states, keys, matrix, targets, folds, args.regularization, args.reference)
                      for name, matrix in zip(("context", "candidate"), matrices, strict=True)}
              for split, folds in splits.items()}
    args.out.write_text(json.dumps(dict(states=len(keys), result=result), indent=2) + "\n", encoding="utf-8")


if __name__ == "__main__":
    main()
