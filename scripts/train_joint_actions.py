#!/usr/bin/env python3
"""Fit a quantized policy for a target change, a move, or both."""

import argparse
from collections import Counter, defaultdict
import csv
import json
import math
from pathlib import Path
from statistics import mean

from train_contact_moves import FEATURE_COUNT as MOTION_FEATURES, FEATURE_SCALE, WEIGHT_SCALE, quantize

TGT_IN = 24
FEATURE_COUNT = 4 + MOTION_FEATURES + TGT_IN + 6
THRESHOLD = FEATURE_SCALE * (WEIGHT_SCALE // 10)


def clipped(value, limit):
    return max(-limit, min(limit, value))


def options(row, singles_only=False):
    movement = json.loads(row["move_features"])
    delta = json.loads(row["target_deltas"])
    if len(movement) != MOTION_FEATURES or len(delta) != TGT_IN:
        raise ValueError(f"Incorrect feature count for {row['arena']}")
    if any(type(x) is not int or abs(x) > FEATURE_SCALE for x in movement):
        raise ValueError(f"Invalid movement features for {row['arena']}")
    if any(type(x) is not int or abs(x) > 254 for x in delta):
        raise ValueError(f"Invalid target features for {row['arena']}")
    aim = [math.trunc(v * FEATURE_SCALE / 254) for v in delta]
    target_actor, old_target, new_target, move_actor, move_target, step = (
        int(row[key]) for key in ("target_actor", "old_target", "new_target", "move_actor", "move_target", "move_step")
    )
    if target_actor == move_actor or old_target == new_target:
        raise ValueError(f"Joint actions must modify different actors in {row['arena']}")
    focus = ((new_target == move_target) - (old_target == move_target)) * FEATURE_SCALE
    coverage = movement[4] - movement[5]
    context = [
        FEATURE_SCALE, min(int(row["own_armed"]), 4) * (FEATURE_SCALE // 4),
        min(int(row["other_armed"]), 4) * (FEATURE_SCALE // 4),
        min(int(row["tick"]), 200) * (FEATURE_SCALE // 200),
    ]
    cost = clipped(int(row["target_cost_delta"]), 4000) * (FEATURE_SCALE // 4000)
    assigned = clipped(int(row["target_assignments"]), 4) * (FEATURE_SCALE // 4)
    base_win, base_score = int(row["baseline_win"]), float(row["baseline_score"])
    if base_win not in {-1, 0, 1} or not math.isfinite(base_score):
        raise ValueError(f"Invalid baseline result for {row['arena']}")
    choices = (
        ("target", (0, target_actor, new_target, 0, 0),
         [*context, *([0] * MOTION_FEATURES), *aim, cost, assigned, FEATURE_SCALE, 0, 0, 0]),
        ("move", (1, 0, 0, move_actor, step),
         [*context, *movement, *([0] * TGT_IN), 0, 0, 0, 0, 0, 0]),
        ("joint", (2, target_actor, new_target, move_actor, step),
         [*context, *movement, *aim, cost, assigned, FEATURE_SCALE, FEATURE_SCALE, focus, coverage]),
    )
    for arm, key, inputs in choices[:2] if singles_only else choices:
        win, score = int(row[f"{arm}_win"]), float(row[f"{arm}_score"])
        if win not in {-1, 0, 1} or not math.isfinite(score):
            raise ValueError(f"Invalid trial result for {row['arena']}/{arm}")
        wdl = (win - base_win) / 2
        utility = math.tanh((score - base_score) / 400)
        yield key, (inputs, wdl, utility)


def load_trials(paths, *, singles_only=False):
    states = {}
    baselines = {}
    for path in paths:
        with path.open(newline="", encoding="utf-8") as file:
            for row in csv.DictReader(file, delimiter="\t"):
                key = row["arena"], row["side"], int(row["tick"])
                if key[1] not in {"Allied", "Enemy"}:
                    raise ValueError(f"Invalid side for {key}")
                baseline = int(row["baseline_win"]), float(row["baseline_score"])
                if baselines.setdefault(key[:2], baseline) != baseline:
                    raise ValueError(f"Inconsistent ordinary match result for {key[:2]}")
                state = states.setdefault(key, {})
                for action, option in options(row, singles_only):
                    if state.setdefault(action, option) != option:
                        raise ValueError(f"Inconsistent outcomes for {key}/{action}")
    return states


def fit(states, regularization=0.5, dense_reward=0.10, *, episode_weighted=False):
    import numpy as np

    if not states:
        raise ValueError("No joint trials to fit")
    ticks_per_episode = Counter(key[:2] for key in states) if episode_weighted else {}
    x, y, w = [], [], []
    for key, options_by_action in states.items():
        weight = 1 / (len(options_by_action) * ticks_per_episode.get(key[:2], 1))
        for inputs, wdl, utility in options_by_action.values():
            x.append(inputs)
            y.append(wdl + dense_reward * utility)
            w.append(weight)
    features = np.asarray(x, dtype=np.float64) / FEATURE_SCALE
    weighted = features * np.asarray(w)[:, None]
    return quantize(np.linalg.solve(
        weighted.T @ features + regularization * np.eye(FEATURE_COUNT), weighted.T @ y,
    ))


def validate_weights(weights):
    if len(weights) != FEATURE_COUNT or any(type(value) is not int or abs(value) > 1_000_000 for value in weights):
        raise ValueError("Joint coefficients must be bounded integers")


def choose(choices, weights):
    best = min(
        ((-sum(a * b for a, b in zip(inputs, weights)), action)
         for action, (inputs, _, _) in choices.items()),
        default=None,
    )
    return best[1] if best and -best[0] >= THRESHOLD else None


def episodes(states):
    grouped = defaultdict(list)
    for key in sorted(states):
        grouped[key[:2]].append(key)
    return grouped


def timing_targets(states, reference_weights):
    """Measure acting now relative to waiting for the reference policy's next order."""
    validate_weights(reference_weights)
    adjusted = {}
    for ticks in episodes(states).values():
        wait_wdl, wait_utility = 0.0, 0.0
        for key in reversed(ticks):
            choices = states[key]
            adjusted[key] = {action: (inputs, wdl - wait_wdl, utility - wait_utility)
                             for action, (inputs, wdl, utility) in choices.items()}
            selected = choose(choices, reference_weights)
            if selected is not None:
                _, wait_wdl, wait_utility = choices[selected]
    return adjusted


def fit_timing(states, reference_weights):
    return fit(timing_targets(states, reference_weights), episode_weighted=True)


def evaluate(states, weights, expected):
    if not states.keys() <= expected or not expected:
        raise ValueError("Invalid joint policy or validation states")
    validate_weights(weights)
    gains = {}
    chosen = [0, 0, 0]
    for state in sorted(expected):
        choices = states.get(state, {})
        action = choose(choices, weights)
        gain = 0.0
        if action is not None:
            _, gain, _ = choices[action]
            chosen[action[0]] += 1
        gains["/".join(map(str, state))] = gain
    return {
        "mean_gain": mean(gains.values()), "choices": chosen, "eligible": len(states),
        "improvements": sum(gain > 0 for gain in gains.values()),
        "regressions": sum(gain < 0 for gain in gains.values()), "per_state": gains,
    }


def evaluate_timing(states, weights, expected):
    validate_weights(weights)
    grouped = episodes(states)
    if not grouped.keys() <= expected or not expected:
        raise ValueError("Invalid timing validation episodes")
    gains = {}
    selected_ticks = Counter()
    chosen = [0, 0, 0]
    for episode in sorted(expected):
        gain = 0.0
        for key in grouped.get(episode, ()):
            action = choose(states[key], weights)
            if action is not None:
                _, gain, _ = states[key][action]
                chosen[action[0]] += 1
                selected_ticks[key[2]] += 1
                break
        gains["/".join(episode)] = gain
    return {
        "mean_gain": mean(gains.values()), "choices": chosen, "eligible": len(grouped),
        "improvements": sum(gain > 0 for gain in gains.values()),
        "regressions": sum(gain < 0 for gain in gains.values()),
        "selected_ticks": dict(selected_ticks), "per_episode": gains,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--singles-only", action="store_true")
    parser.add_argument("--timing-reference", type=Path)
    parser.add_argument("trials", type=Path, nargs="+")
    args = parser.parse_args()
    states = load_trials(args.trials, singles_only=args.singles_only)
    if args.timing_reference:
        reference = json.loads(args.timing_reference.read_text(encoding="utf-8"))["coefficients"]
        weights = fit_timing(states, reference)
        report = evaluate_timing(states, weights, episodes(states).keys())
        del report["per_episode"]
    else:
        weights = fit(states)
        report = evaluate(states, weights, states.keys())
        del report["per_state"]
    args.out.write_text(json.dumps({"coefficients": weights}, allow_nan=False), encoding="utf-8")
    print(json.dumps(report, allow_nan=False))


if __name__ == "__main__":
    main()
