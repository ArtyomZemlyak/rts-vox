#!/usr/bin/env python3
"""Fit a committed opening policy from complete paired self-play action tables."""

import argparse
import csv
import json
import math
from pathlib import Path
from statistics import mean
from time import perf_counter

from train_battle_meta_rl import QUANTIZATION, save_policy
from train_opening_scout import scenario_group


OPENING_INPUTS = 22


def load_tables(sources, actions):
    states = {}
    for source in sources:
        opponent, separator, path = source.partition("=")
        if not separator or not opponent or not path:
            raise ValueError(f"Expected opponent=table.tsv, received {source!r}")
        with Path(path).open(encoding="utf-8", newline="") as stream:
            for row in csv.DictReader(stream, delimiter="\t"):
                key = row["arena"], row["side"]
                action, win, score = int(row["action"]), int(row["win"]), float(row["score"])
                features = json.loads(row["features"])
                if (key[1] not in ("Allied", "Enemy") or int(row["tick"]) != 0
                        or not 0 <= action < actions or win not in (-1, 0, 1)
                        or not math.isfinite(score) or len(features) != OPENING_INPUTS
                        or any(type(value) is not int or not 0 <= value <= 127 for value in features)):
                    raise ValueError(f"Invalid opening row in {path} for {key}/{action}")
                initial, opponents = states.setdefault(key, (features, {}))
                outcomes = opponents.setdefault(opponent, {})
                if features != initial or action in outcomes:
                    raise ValueError(f"Inconsistent action table in {path} for {key}/{opponent}/{action}")
                outcomes[action] = win, score
    expected = set(range(actions))
    for key, (_, opponents) in states.items():
        if any(outcomes.keys() != expected for outcomes in opponents.values()):
            raise ValueError(f"Incomplete action table for {key}")
    if not states:
        raise ValueError("No complete action tables")
    return states


def fit(states, keys, excluded, actions, reference, regularization, device, robust):
    import numpy as np

    x = np.asarray([[*(value / 127 for value in states[key][0]), 1.0] for key in keys])
    target = []
    for key in keys:
        _, opponents = states[key]
        # All proposed tactics face the exact same starting state and opponent.
        deltas = []
        for outcomes in opponents.values():
            baseline, score = outcomes[reference]
            deltas.append([(outcomes[action][0] - baseline) / 2
                           + .15 * math.tanh((outcomes[action][1] - score) / 140)
                           for action in range(actions)])
        target.append(np.min(deltas, axis=0) if robust else np.mean(deltas, axis=0))
    y = np.asarray(target)
    buckets = [(scenario_group(arena, "family"), arena.split("_", 1)[0]) for arena, _ in keys]
    weights = np.asarray([[key not in held for key in keys] for held in excluded], dtype=np.float64)
    for row in weights:
        for bucket in set(buckets):
            mask = [value == bucket for value in buckets]
            total = row[mask].sum()
            if total:
                row[mask] /= total
    penalty = regularization * np.eye(x.shape[1])
    if device == "cuda":
        import torch

        x, y, weights, penalty = (torch.from_numpy(a).to("cuda") for a in (x, y, weights, penalty))
        xtw = x.T * weights[:, None, :]
        coefficients = torch.linalg.solve(xtw @ x + penalty, xtw @ y)
        coefficients = (coefficients * QUANTIZATION).round().int().cpu().numpy()
    else:
        xtw = x.T * weights[:, None, :]
        coefficients = np.linalg.solve(xtw @ x + penalty, xtw @ y)
        coefficients = np.rint(coefficients * QUANTIZATION).astype(np.int32)
    coefficients[:, -1, reference] += 1
    return coefficients.transpose(0, 2, 1)


def evaluate(states, keys, coefficients, reference):
    import numpy as np

    rows = []
    for arena, side in keys:
        initial, opponents = states[arena, side]
        features = [*initial, 127]
        action = int(np.argmax(coefficients[arena, side] @ features))
        for opponent, outcomes in opponents.items():
            rows.append(dict(arena=arena, side=side, opponent=opponent, action=action,
                             win=outcomes[action][0], reference=outcomes[reference][0]))
    return dict(points=mean((row["win"] + 1) / 2 for row in rows),
                reference_points=mean((row["reference"] + 1) / 2 for row in rows),
                gains=sum(row["win"] > row["reference"] for row in rows),
                regressions=sum(row["win"] < row["reference"] for row in rows),
                rows=rows)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--actions", required=True, type=int)
    parser.add_argument("--reference", type=int, default=1)
    parser.add_argument("--regularization", type=float, default=.75)
    parser.add_argument("--worst-opponent", action="store_true")
    parser.add_argument("--device", choices=("cpu", "cuda"), default="cpu")
    parser.add_argument("--out", required=True, type=Path)
    parser.add_argument("--report", required=True, type=Path)
    parser.add_argument("tables", metavar="opponent=table.tsv", nargs="+")
    args = parser.parse_args()
    if args.actions < 2 or not 0 <= args.reference < args.actions:
        parser.error("Choose at least two actions and a reference in that action set")
    if not math.isfinite(args.regularization) or args.regularization <= 0:
        parser.error("Regularization must be finite and positive")

    states = load_tables(args.tables, args.actions)
    keys = list(states)
    folds = [("all", set())]
    for split in ("seed", "family"):
        groups = sorted({scenario_group(key[0], split) for key in keys})
        if len(groups) > 1:
            folds.extend((split, {key for key in keys if scenario_group(key[0], split) == group})
                         for group in groups)
    start = perf_counter()
    weights = fit(states, keys, [held for _, held in folds], args.actions, args.reference,
                  args.regularization, args.device, args.worst_opponent)
    elapsed_ms = (perf_counter() - start) * 1000
    args.out.parent.mkdir(parents=True, exist_ok=True)
    save_policy(args.out, weights[0])
    groups = {}
    for (split, held), model in zip(folds, weights, strict=True):
        if held:
            groups.setdefault(split, {}).update((key, model) for key in held)
    result = {split: evaluate(states, keys, models, args.reference) for split, models in groups.items()}
    args.report.parent.mkdir(parents=True, exist_ok=True)
    args.report.write_text(json.dumps(dict(states=len(keys), actions=args.actions, reference=args.reference,
                                           device=args.device, fit_ms=elapsed_ms, result=result), indent=2),
                           encoding="utf-8")
    print(json.dumps({split: {key: value for key, value in data.items() if key != "rows"}
                      for split, data in result.items()}), flush=True)


if __name__ == "__main__":
    main()
