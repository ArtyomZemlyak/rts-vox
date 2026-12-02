#!/usr/bin/env python3
"""Fit a plan ranker on short simulations paired with full match outcomes."""

import argparse
import csv
import json
import math
from pathlib import Path
from statistics import mean

PLANS = (
    "base", "stop-opening", "focus", "left", "right", "spread", "position", "quorum", "pressure", "cover",
    "counter-battery", "exposed-targets", "screen-shelter", "screen-spread",
    "volley-1", "volley-2", "volley-3", "reload-move", "paired-volley", "cover-volley", "aim-commit",
    "opening-pair", "opening-pair-move",
    "cover-commit", "cover-commit-move", "cover-withdrawal", "assigned-salvo",
    "joint-salvo", "joint-salvo-move", "joint-salvo-live",
    "opening-counterfire", "opening-screen", "opening-screen-extended",
    "opening-screen-after-volley", "opening-screen-pair", "opening-screen-alt",
    "reload-cover", "reload-cover-pair", "reload-cover-alt", "reload-cover-pair-alt",
    "reload-cover-left", "reload-cover-right",
    "evade-reload", "evade-round",
    "battery-commit", "battery-commit-all",
    "brief-left", "brief-right", "brief-focus", "brief-spread",
    "one-focus", "one-spread", "one-left", "one-right",
    "shot-focus", "shot-spread", "shot-left", "shot-right",
    "actor-shot-focus", "actor-shot-spread", "actor-shot-left", "actor-shot-right",
    "committed-volley", "committed-cover",
    "salvo-sidestep", "salvo-withdraw",
    "pressure-lock", "pressure-advance", "anchor-pair", "aim-spread",
    "aim-flank-left", "aim-flank-right",
    "disengage-one", "disengage-pair",
    "approach-intercept", "covered-approach", "covered-approach-alt", "suppression-withdrawal",
    "split-approach", "split-approach-free", "split-approach-alt", "opening-escape",
    *(f"assignment-{rank}" for rank in range(1, 17)),
    *(f"maneuver-{rank}" for rank in range(1, 9)),
    *(f"sustain-{rank}" for rank in range(1, 5)),
)
FEATURES = 27
SHORT_MARGIN = 12.0
MODEL_MARGIN = 127 * 1000
OPENING_FEATURES = frozenset((0, 10, 11, 12, 15, *range(18, FEATURES)))


def load_trials(paths, *, outcomes_required=True, transform=None):
    states = {}
    for path in paths:
        with path.open(newline="", encoding="utf-8") as file:
            for record in csv.DictReader(file, delimiter="\t"):
                key = record["arena"], record["side"]
                plan = record["plan"]
                inputs = tuple(json.loads(record["features"]))
                delta = float(record["short_delta"])
                win, score = None, None
                raw_win, raw_score = record.get("win"), record.get("score")
                if outcomes_required or raw_win or raw_score:
                    if not raw_win or not raw_score:
                        raise ValueError(f"Incomplete outcome for {key}/{plan}")
                    win, score = int(raw_win), float(raw_score)
                    if win not in {-1, 0, 1} or not math.isfinite(score):
                        raise ValueError(f"Invalid outcome for {key}/{plan}")
                if key[1] not in {"Allied", "Enemy"} or plan not in PLANS:
                    raise ValueError(f"Unknown plan, side, or outcome for {key}")
                if not math.isfinite(delta):
                    raise ValueError(f"Invalid score for {key}/{plan}")
                if len(inputs) != FEATURES or any(type(v) is not int or abs(v) > 127 for v in inputs):
                    raise ValueError(f"Invalid short forecast features for {key}/{plan}")
                choices = states.setdefault(key, {})
                if plan in choices:
                    raise ValueError(f"Duplicate outcome for {key}/{plan}")
                if plan == "base" and delta != 0:
                    raise ValueError("Every search state requires its ordinary baseline")
                forecast = inputs, delta, win, score
                choices[plan] = forecast if transform is None else transform(key, plan, forecast, record)
    if not states or any("base" not in choices for choices in states.values()):
        raise ValueError("Every search state requires its ordinary baseline")
    return states


def fit(states, regularization=0.5, *, opening_only=False):
    import numpy as np

    x, y, w = [], [], []
    for choices in states.values():
        _, _, baseline_win, baseline_score = choices["base"]
        for plan, (inputs, _, win, score) in choices.items():
            if plan != "base":
                x.append(tuple(value if i in OPENING_FEATURES else 0 for i, value in enumerate(inputs))
                         if opening_only else inputs)
                y.append((win - baseline_win) / 2 + 0.1 * math.tanh((score - baseline_score) / 400))
                w.append(1 / (len(choices) - 1))
    if not x:
        raise ValueError("Plan search training needs a non-baseline alternative")
    features = np.asarray(x, dtype=np.float64) / 127
    weighted = features * np.asarray(w)[:, None]
    weights = np.linalg.solve(
        weighted.T @ features + regularization * np.eye(FEATURES), weighted.T @ y,
    )
    return [round(10_000 * value) for value in weights]


def select(choices, mode, weights=None):
    if mode == "base":
        return "base"
    if mode == "oracle":
        return max((plan for plan in PLANS if plan in choices), key=lambda plan: choices[plan][2])
    best_plan = "base"
    best_score = (SHORT_MARGIN if mode == "short" else MODEL_MARGIN) - 1
    for plan in PLANS[1:]:
        if plan not in choices:
            continue
        inputs, delta, _, _ = choices[plan]
        score = delta if mode == "short" else sum(a * b for a, b in zip(inputs, weights))
        if score >= (SHORT_MARGIN if mode == "short" else MODEL_MARGIN) and score > best_score:
            best_plan, best_score = plan, score
    return best_plan


def evaluate(states, mode, weights=None):
    if mode not in {"base", "short", "oracle", "learned"}:
        raise ValueError(f"Unknown search evaluation {mode}")
    if mode == "learned" and (len(weights) != FEATURES or any(
        type(value) is not int or abs(value) > 1_000_000 for value in weights
    )):
        raise ValueError("Invalid planner coefficients")
    counts = dict.fromkeys(PLANS, 0)
    points = {}
    gains = {}
    choices_by_match = {}
    for key, choices in states.items():
        plan = select(choices, mode, weights)
        name = "/".join(key)
        counts[plan] += 1
        points[name] = (choices[plan][2] + 1) / 2
        gains[name] = (choices[plan][2] - choices["base"][2]) / 2
        choices_by_match[name] = plan
    return {
        "points": mean(points.values()), "gain": mean(gains.values()), "choices": counts,
        "improvements": sum(gain > 0 for gain in gains.values()),
        "regressions": sum(gain < 0 for gain in gains.values()),
        "per_match": points, "selected": choices_by_match,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--opening-only", action="store_true")
    parser.add_argument("trials", type=Path, nargs="+")
    args = parser.parse_args()
    states = load_trials(args.trials)
    weights = fit(states, opening_only=args.opening_only)
    args.out.write_text(json.dumps({"coefficients": weights}, allow_nan=False), encoding="utf-8")
    for mode in ("base", "short", "learned", "oracle"):
        result = evaluate(states, mode, weights)
        del result["per_match"], result["selected"]
        print(json.dumps({"mode": mode, **result}, allow_nan=False))


if __name__ == "__main__":
    main()
