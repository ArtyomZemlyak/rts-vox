#!/usr/bin/env python3
"""Fit a one-decision lateral movement policy from full-match counterfactuals."""

import argparse
import csv
import json
import math
from pathlib import Path
from statistics import mean

KINDS = ("Artillery", "Commander", "Spider", "Strider", "Tank")
FEATURE_COUNT = 10 + len(KINDS)
INTERACTION_FEATURE_COUNT = FEATURE_COUNT * (FEATURE_COUNT + 1) // 2
FEATURE_SCALE = 12_000
WEIGHT_SCALE = 10_000
THRESHOLD = 0.20


def features(row):
    reload, clear, before, after, switches, gap, old_range, new_range = (
        int(row[key]) for key in ("reload", "clear_before", "exposed_before", "exposed_after",
                                 "auto_switch", "friendly_gap", "distance_before", "distance_after")
    )
    return [
        FEATURE_SCALE, min(int(row["tick"]), 80) * 150, min(reload, 80) * 150,
        clear * FEATURE_SCALE, min(before, 4) * 3_000, min(after, 4) * 3_000,
        switches * FEATURE_SCALE, min(gap, 400) * 30, min(old_range, 1000) * 12,
        min(max(new_range - old_range, -96), 96) * 125,
        *(FEATURE_SCALE * (row["kind"] == kind) for kind in KINDS),
    ]


def interaction_features(inputs):
    return [
        *inputs,
        *(math.trunc(left * right / FEATURE_SCALE)
          for index, left in enumerate(inputs[1:], 1) for right in inputs[index:]),
    ]


def load_trials(paths):
    rows = {}
    for path in paths:
        with path.open(newline="", encoding="utf-8") as file:
            for row in csv.DictReader(file):
                arena = row["arena"]
                side = row.get("side")
                if side is not None:
                    if side not in {"Allied", "Enemy"}:
                        raise ValueError(f"Invalid trial side for {arena}")
                    arena = f"{arena}/{side}"
                group = arena, int(row["tick"])
                baseline, move = int(row["attack_win"]), int(row["move_win"])
                if baseline not in {-1, 0, 1} or move not in {-1, 0, 1}:
                    raise ValueError(f"Invalid trial outcome for {group}")
                options = rows.setdefault(group, [])
                actor, step = int(row["actor"]), int(row["step"])
                if any(option[0:2] == (actor, step) for option in options):
                    raise ValueError(f"Duplicate movement trial for {group} actor {actor}")
                if options and baseline != options[0][3]:
                    raise ValueError(f"Baseline result differs within {group}")
                options.append((actor, step, features(row), baseline, (move - baseline) / 2))
    return rows


def fit(trials, regularization, *, interactions=False):
    import numpy as np

    x, y, w = [], [], []
    for group in trials.values():
        for _, _, inputs, _, gain in group:
            x.append(interaction_features(inputs) if interactions else inputs)
            y.append(gain)
            w.append(1.0 / len(group))
    features = np.asarray(x, dtype=np.float64) / FEATURE_SCALE
    weighted = features * np.asarray(w)[:, None]
    return np.linalg.solve(
        weighted.T @ features + regularization * np.eye(features.shape[1]),
        weighted.T @ y,
    ).tolist()


def quantize(weights):
    return [round(weight * WEIGHT_SCALE) for weight in weights]


def evaluate(trials, weights, expected, *, quantized=False):
    if not trials or not trials.keys() <= expected or len(weights) not in {FEATURE_COUNT, INTERACTION_FEATURE_COUNT}:
        raise ValueError("Movement trials or policy shape differ from the declaration")
    if not all(math.isfinite(value) for value in weights):
        raise ValueError("Movement weights must be finite")
    if quantized and any(type(value) is not int or abs(value) > 1_000_000 for value in weights):
        raise ValueError("Movement coefficients must be bounded integers")
    threshold = FEATURE_SCALE * (WEIGHT_SCALE // 5 if quantized else THRESHOLD)
    gains = {}
    chosen = 0
    oracle = []
    for key in sorted(expected):
        options = trials.get(key, [])
        oracle.append(max((0.0, *(option[4] for option in options))))
        if not options:
            gains[key] = 0.0
            continue
        inputs = [option[2] for option in options]
        if len(weights) == INTERACTION_FEATURE_COUNT:
            inputs = [interaction_features(values) for values in inputs]
        scores = [sum(w * x for w, x in zip(weights, values)) for values in inputs]
        index = max(range(len(options)), key=lambda index: (scores[index], -options[index][0], options[index][1]))
        if scores[index] >= threshold:
            gains[key] = options[index][4]
            chosen += 1
        else:
            gains[key] = 0.0
    return {
        "mean_gain": mean(gains.values()), "evaluated_states": len(expected), "chosen": chosen,
        "improvements": sum(gain > 0 for gain in gains.values()),
        "regressions": sum(gain < 0 for gain in gains.values()),
        "oracle_gain": mean(oracle),
        "per_state": {f"{arena}/{tick}": gain for (arena, tick), gain in gains.items()},
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--regularization", type=float, default=0.5)
    parser.add_argument("--interactions", action="store_true")
    parser.add_argument("--quantized", action="store_true", help="Write integer coefficients for the match worker")
    parser.add_argument("trials", type=Path, nargs="+")
    args = parser.parse_args()
    if not 0 < args.regularization < math.inf:
        parser.error("Choose positive finite regularization")
    trials = load_trials(args.trials)
    if not trials:
        parser.error("No movement trials to fit")
    weights = fit(trials, args.regularization, interactions=args.interactions)
    if args.quantized:
        weights = quantize(weights)
    summary = evaluate(trials, weights, trials.keys(), quantized=args.quantized)
    key = "coefficients" if args.quantized else "weights"
    args.out.write_text(json.dumps({key: weights}, allow_nan=False), encoding="utf-8")
    del summary["per_state"]
    print(json.dumps(summary, allow_nan=False))


if __name__ == "__main__":
    main()
