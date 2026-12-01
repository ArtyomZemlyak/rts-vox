#!/usr/bin/env python3
"""Fit an opening policy that selects a sustained formation strategy."""

import argparse
import csv
import json
import math
from pathlib import Path
from statistics import mean

STRATEGIES = ("base", "focus", "left", "right", "position", "quorum")
INPUTS = 20
THRESHOLD = 127 * 1000


def load_trials(paths):
    states = {}
    for path in paths:
        with path.open(newline="", encoding="utf-8") as file:
            for row in csv.DictReader(file, delimiter="\t"):
                key = row["arena"], row["side"]
                arm = row["strategy"]
                inputs = tuple(json.loads(row["features"]))
                win, score = int(row["win"]), float(row["score"])
                if key[1] not in {"Allied", "Enemy"} or arm not in STRATEGIES:
                    raise ValueError(f"Unknown formation or side for {key}")
                if len(inputs) != INPUTS or any(type(x) is not int or abs(x) > 127 for x in inputs):
                    raise ValueError(f"Invalid formation input for {key}")
                if win not in {-1, 0, 1} or not math.isfinite(score):
                    raise ValueError(f"Invalid formation result for {key}")
                choices = states.setdefault(key, {})
                if arm in choices:
                    raise ValueError(f"Duplicate formation trial for {key}/{arm}")
                effects = tuple(int(row[field]) for field in ("edited_ticks", "attacks", "moves"))
                if any(value < 0 for value in effects) or effects[0] > sum(effects[1:]):
                    raise ValueError(f"Invalid orders for {key}/{arm}")
                choices[arm] = inputs, win, score, effects
    if not states or any("base" not in choices for choices in states.values()):
        raise ValueError("Formation trials require the ordinary match for every state")
    return states


def fit(states, regularization=0.5, *, position_plans=False):
    import numpy as np

    def fit_family(arms):
        x, y, w = [], [], []
        for choices in states.values():
            relevant = [choices[arm] for arm in arms if arm in choices]
            _, baseline, utility, _ = choices["base"]
            for inputs, result, score, _ in relevant:
                x.append(inputs)
                y.append((result - baseline) / 2 + 0.1 * math.tanh((score - utility) / 400))
                w.append(1 / len(relevant))
        if not x:
            return [0] * INPUTS
        features = np.asarray(x, dtype=np.float64) / 127
        weighted = features * np.asarray(w)[:, None]
        weights = np.linalg.solve(
            weighted.T @ features + regularization * np.eye(INPUTS), weighted.T @ y,
        )
        return [round(10_000 * value) for value in weights]

    focus = fit_family(("focus",))
    if position_plans:
        position = fit_family(("position",))
        quorum = fit_family(("quorum",))
        return [0] * INPUTS + focus + [0] * (2 * INPUTS) + position + quorum
    flank = fit_family(("left", "right"))
    return [0] * INPUTS + focus + flank + flank


def evaluate(states, coefficients):
    if len(coefficients) not in {4 * INPUTS, len(STRATEGIES) * INPUTS} or any(
        type(value) is not int or abs(value) > 1_000_000 for value in coefficients
    ):
        raise ValueError("Invalid formation coefficients")
    counts = dict.fromkeys(STRATEGIES, 0)
    observed = {}
    multi_tick = 0
    for key, choices in states.items():
        best_score = THRESHOLD - 1
        chosen = "base"
        for index, arm in enumerate(STRATEGIES[1:len(coefficients) // INPUTS], 1):
            if arm in choices:
                inputs, _, _, _ = choices[arm]
                score = sum(a * b for a, b in zip(inputs, coefficients[index * INPUTS:(index + 1) * INPUTS]))
                if score > best_score:
                    best_score, chosen = score, arm
        counts[chosen] += 1
        _, win, _, effects = choices[chosen]
        multi_tick += effects[0] > 1
        observed["/".join(key)] = (win - choices["base"][1]) / 2
    return {
        "gain": mean(observed.values()), "choices": counts, "multi_tick": multi_tick,
        "improvements": sum(gain > 0 for gain in observed.values()),
        "regressions": sum(gain < 0 for gain in observed.values()),
        "per_match": observed,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--position-plans", action="store_true")
    parser.add_argument("trials", type=Path, nargs="+")
    args = parser.parse_args()
    states = load_trials(args.trials)
    coefficients = fit(states, position_plans=args.position_plans)
    metrics = evaluate(states, coefficients)
    del metrics["per_match"]
    args.out.write_text(json.dumps({"coefficients": coefficients}, allow_nan=False), encoding="utf-8")
    print(json.dumps(metrics, allow_nan=False))


if __name__ == "__main__":
    main()
