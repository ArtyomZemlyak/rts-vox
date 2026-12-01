#!/usr/bin/env python3
"""Fit a headless self-play controller over the game's existing tactical policies."""

import argparse
import csv
import json
import math
import os
import subprocess
from pathlib import Path

from score_battle_ai_ml import summarize

INPUTS = 14
QUANTIZATION = 10_000


def save_policy(path, parameters):
    coefficients = parameters.reshape(-1)
    if any(abs(int(value)) > 1_000_000 for value in coefficients):
        raise ValueError("Self-play coefficients exceed the runtime range")
    path.write_text(",".join(str(int(value)) for value in coefficients), encoding="utf-8")


def load_policy(path, actions):
    import numpy as np

    coefficients = [int(value) for value in path.read_text(encoding="utf-8").strip().split(",")]
    if len(coefficients) != actions * (INPUTS + 1):
        raise ValueError(f"{path} does not match the selected tactical packs")
    if any(abs(value) > 1_000_000 for value in coefficients):
        raise ValueError(f"{path} exceeds the runtime coefficient range")
    return np.asarray(coefficients, dtype=np.int32).reshape(actions, INPUTS + 1)


def read_rollout(match_path, trace_path, actions, expected_matches):
    with match_path.open(encoding="utf-8", newline="") as file:
        rows = list(csv.DictReader(file))
    summary = summarize(rows)
    rewards = {(row["arena"], row["side"]): int(row["win"]) for row in rows}
    if len(rows) != expected_matches or len(rewards) != expected_matches:
        raise ValueError(f"Expected {expected_matches} distinct mirrored matches, received {len(rewards)}")
    trajectories = {}
    with trace_path.open(encoding="utf-8", newline="") as file:
        for row in csv.DictReader(file, delimiter="\t"):
            key = row["arena"], row["side"]
            state = json.loads(row["features"])
            action, tick = int(row["action"]), int(row["tick"])
            if len(state) != INPUTS or any(type(value) is not int or not 0 <= value <= 127 for value in state):
                raise ValueError(f"Invalid state feature vector for {key}")
            if not 0 <= action < actions or int(row["reward"]) != rewards[key]:
                raise ValueError(f"Invalid self-play action or reward for {key}")
            trajectory = trajectories.setdefault(key, [])
            if trajectory and tick <= trajectory[-1][0]:
                raise ValueError(f"Non-monotonic decision ticks for {key}")
            trajectory.append((tick, state, action))
    if trajectories.keys() != rewards.keys():
        raise ValueError("Some mirrored matches are missing their decision trajectory")
    return summary, trajectories, rewards


def paired_rewards(path, rewards, match_path=None):
    baseline = {}
    baseline_scores = {}
    with path.open(encoding="utf-8", newline="") as file:
        for row in csv.DictReader(file):
            key = row["arena"], row["side"]
            outcome = int(row["win"])
            if outcome not in {-1, 0, 1} or key in baseline:
                raise ValueError(f"Invalid paired baseline outcome for {key}")
            baseline[key] = outcome
            if match_path is not None:
                score = float(row["score"])
                if not math.isfinite(score):
                    raise ValueError(f"Invalid paired baseline score for {key}")
                baseline_scores[key] = score
    if baseline.keys() != rewards.keys():
        raise ValueError("The self-play and baseline matches differ")
    advantages = {key: (reward - baseline[key]) / 2 for key, reward in rewards.items()}
    if match_path is not None:
        with match_path.open(encoding="utf-8", newline="") as file:
            scores = {(row["arena"], row["side"]): float(row["score"]) for row in csv.DictReader(file)}
        if scores.keys() != rewards.keys():
            raise ValueError("The self-play scores and rewards differ")
        for key in advantages:
            utility = math.tanh((scores[key] - baseline_scores[key]) / 140)
            advantages[key] = 0.75 * advantages[key] + 0.25 * utility
    return advantages


def fit_values(parameters, trajectories, rewards, discount, regularization):
    import numpy as np

    states, actions, returns, weights = [], [], [], []
    for key, trajectory in trajectories.items():
        for index, (_, state, action) in enumerate(trajectory):
            states.append([*(value / 127 for value in state), 1.0])
            actions.append(action)
            returns.append(rewards[key] * discount ** (len(trajectory) - index - 1))
            weights.append(1.0 / len(trajectory))
    x = np.asarray(states, dtype=np.float64)
    actions = np.asarray(actions)
    y = np.asarray(returns, dtype=np.float64)
    w = np.asarray(weights, dtype=np.float64)
    values = parameters.astype(np.float64) / QUANTIZATION
    regularizer = regularization * np.eye(INPUTS + 1)
    for action, old in enumerate(values):
        selected = actions == action
        if not selected.any():
            continue
        features, target, weight = x[selected], y[selected], w[selected]
        weighted = features * weight[:, None]
        values[action] = np.linalg.solve(
            weighted.T @ features + regularizer,
            weighted.T @ target + regularizer @ old,
        )
    return np.rint(values * QUANTIZATION).astype(np.int32)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--rust-bin", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--seed", type=int, required=True)
    parser.add_argument("--iterations", type=int, default=3)
    parser.add_argument("--variants", type=int, choices=range(1, 9), default=2)
    parser.add_argument("--exploration", type=int, choices=range(1, 1001), default=250)
    parser.add_argument("--discount", type=float, default=0.98)
    parser.add_argument("--regularization", type=float, default=0.3)
    parser.add_argument("--threads", type=int, choices=range(1, 5), default=4)
    parser.add_argument("--mixed-armies", action="store_true")
    parser.add_argument("--initial-policy", type=Path)
    parser.add_argument("--paired-reward", action="store_true")
    parser.add_argument("--dense-reward", action="store_true")
    parser.add_argument("packs", type=Path, nargs="+")
    args = parser.parse_args()
    if (
        args.iterations < 1
        or not 0 <= args.seed <= 2**64 - args.iterations
        or not 0 < args.discount <= 1
        or not 0 < args.regularization < float("inf")
    ):
        parser.error("Choose positive finite training parameters and valid arena seeds")
    if args.dense_reward and not args.paired_reward:
        parser.error("--dense-reward requires --paired-reward")

    os.environ.setdefault("OPENBLAS_NUM_THREADS", "1")
    import numpy as np

    output = args.out.resolve()
    work = output.parent / (output.stem + "-rollouts")
    work.mkdir(parents=True, exist_ok=True)
    packs = [str(pack.resolve(strict=True)) for pack in args.packs]
    actions = len(packs) + 1
    if args.initial_policy:
        parameters = load_policy(args.initial_policy, actions)
    else:
        parameters = np.zeros((actions, INPUTS + 1), dtype=np.int32)
    worker = str(args.rust_bin.resolve(strict=True))
    for index in range(args.iterations):
        current = work / f"policy-{index:03d}.tsv"
        trace = work / f"trajectories-{index:03d}.tsv"
        report = work / f"matches-{index:03d}.csv"
        baseline = work / f"baseline-{index:03d}.csv"
        arena_options = ["--mixed-armies"] if args.mixed_armies else []
        if args.paired_reward:
            arena_options.append(f"--baseline-out={baseline}")
        save_policy(current, parameters)
        # Freeze the opponent for the round, then let both sides use the updated policy next round.
        subprocess.run(
            [worker, "--rollout-meta", str(current), str(current), str(trace), str(report),
             str(args.seed + index), str(args.variants), str(args.exploration), *packs, *arena_options],
            env={**os.environ, "RTS_ML_THREADS": str(args.threads)},
            check=True,
        )
        summary, trajectories, rewards = read_rollout(report, trace, actions, 20 * args.variants)
        if args.paired_reward:
            rewards = paired_rewards(baseline, rewards, report if args.dense_reward else None)
        updated = fit_values(parameters, trajectories, rewards, args.discount, args.regularization)
        action_counts = [
            sum(action == index for steps in trajectories.values() for _, _, action in steps)
            for index in range(actions)
        ]
        changed = int(np.count_nonzero(updated != parameters))
        parameters = updated
        print(json.dumps({
            "iteration": index + 1,
            "seed": args.seed + index,
            "action_counts": action_counts,
            "changed_weights": changed,
            "wins": summary["wins"],
            "draws": summary["draws"],
            "losses": summary["losses"],
        }), flush=True)
    save_policy(output, parameters)


if __name__ == "__main__":
    main()
