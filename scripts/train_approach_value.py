#!/usr/bin/env python3
"""Fit and evaluate the value of changing an RTS opening before contact."""

import argparse
import csv
import json
from collections import Counter, defaultdict
from pathlib import Path
from statistics import mean, median
from time import perf_counter

from train_plan_search import FEATURES, SHORT_MARGIN

OFFSETS = (0, 40, 80, 160)
COLUMNS = ("short_score", *(f"score_after_{offset}" for offset in OFFSETS[1:]))
INPUTS = 2 * len(OFFSETS) + FEATURES + 2
SCALE = 10_000
MIN_GAIN = 0.06


def load_trials(paths):
    import numpy as np

    frames = defaultdict(dict)
    for path in paths:
        with path.open(newline="", encoding="utf-8") as file:
            for row in csv.DictReader(file, delimiter="\t"):
                key = row["arena"], row["side"]
                plan = row["plan"]
                fields = json.loads(row["features"])
                win = int(row["win"])
                scores = np.array([float(row[name]) for name in COLUMNS])
                full_score = float(row["score"])
                tick = int(row["phase_tick"])
                if (key[1] not in {"Allied", "Enemy"} or win not in {-1, 0, 1} or tick < 0
                        or len(fields) != FEATURES or any(type(v) is not int or abs(v) > 127 for v in fields)
                        or not np.isfinite(scores).all() or not np.isfinite(full_score)):
                    raise ValueError(f"Invalid trajectory for {key}/{plan}")
                if plan in frames[key]:
                    raise ValueError(f"Duplicate trajectory for {key}/{plan}")
                frames[key][plan] = (scores, np.asarray(fields) / 127, tick, (win + 1) / 2, full_score)
    if not frames or any("base" not in choices for choices in frames.values()):
        raise ValueError("Every state requires a base trajectory")
    return frames


def inputs(row, base):
    import numpy as np

    scores, fields, tick, _, _ = row
    delta = scores - base[0]
    return np.concatenate((np.clip(delta / 400, -1.5, 1.5),
                           np.sign(delta) * np.log1p(np.abs(delta) / 0.04) / 10,
                           fields - base[1], (1., tick / 100)))


def fit(frames):
    import numpy as np

    rows = [(inputs(row, choices["base"]), row[3] - choices["base"][3], 1 / (len(choices) - 1))
            for choices in frames for plan, row in choices.items() if plan != "base"]
    if not rows or not any(y != 0 for _, y, _ in rows):
        return np.zeros(INPUTS, dtype=np.int32)
    matrix, labels, influences = map(np.array, zip(*rows))
    weighted = matrix.T * influences
    weights = np.linalg.solve(weighted @ matrix + 0.8 * np.eye(INPUTS), weighted @ labels)
    return np.rint(weights * SCALE).astype(np.int32)


def pick(choices, rank, margin):
    base = choices["base"]
    selected, best = "base", 0
    for plan, row in choices.items():
        if plan == "base":
            continue
        delta = rank(row, base)
        if delta > best and delta >= margin:
            selected, best = plan, delta
    return selected


def write_weights(path, weights):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(",".join(map(str, weights.tolist())) + "\n", encoding="ascii")


def group_of(key, mode):
    family, seed = key[0].split("_")[1:3]
    return seed if mode == "seed" else family


def report_policy(frames, selected):
    rows = {key: frames[key][plan] for key, plan in selected.items()}
    families = sorted({group_of(key, "family") for key in frames})
    return {
        "points": mean(row[3] for row in rows.values()),
        "family_points": {family: mean(row[3] for key, row in rows.items() if group_of(key, "family") == family)
                          for family in families},
        "mean_full_score_delta": mean(row[4] - frames[key]["base"][4] for key, row in rows.items()),
        "choices": dict(Counter(selected.values())),
        "selected": {"/".join(key): [selected[key], int(2 * row[3] - 1), row[4]] for key, row in rows.items()},
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--evaluate", choices=("approach", "generated"))
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--weights-dir", type=Path)
    parser.add_argument("--train-all", type=Path)
    parser.add_argument("trials", nargs="+", type=Path)
    args = parser.parse_args()
    pool = load_trials(args.trials)
    frames = {key: choices for key, choices in pool.items() if not args.evaluate or key[0].startswith(args.evaluate + "_")}
    if not frames:
        parser.error("The requested deployment has no trajectories")
    choices = {
        "continue": dict.fromkeys(frames, "base"),
        "oracle": {key: max(plans, key=lambda plan: plans[plan][3]) for key, plans in frames.items()},
    }
    for index, offset in enumerate(OFFSETS):
        choices[f"score_{offset}"] = {
            key: pick(plans, lambda row, base: row[0][index] - base[0][index], SHORT_MARGIN)
            for key, plans in frames.items()
        }
    elapsed = []
    for split in ("seed", "family"):
        groups = sorted({group_of(key, split) for key in frames})
        if len(groups) < 2:
            continue
        selected = {}
        for held_out in groups:
            start = perf_counter()
            weights = fit(plans for key, plans in pool.items() if group_of(key, split) != held_out)
            elapsed.append(1000 * (perf_counter() - start))
            if args.weights_dir:
                write_weights(args.weights_dir / f"weights-{split}-{held_out}.txt", weights)
            selected.update((key, pick(plans, lambda row, base: float(inputs(row, base) @ weights) / SCALE, MIN_GAIN))
                            for key, plans in frames.items() if group_of(key, split) == held_out)
        choices[f"learn_{split}"] = selected
    if args.train_all:
        write_weights(args.train_all, fit(pool.values()))
    output = {
        "training_pool_states": len(pool), "states": len(frames), "branches": sum(map(len, frames.values())),
        "median_cpu_ms": median(elapsed) if elapsed else None,
        "result": {mode: report_policy(frames, selected) for mode, selected in choices.items()},
    }
    args.out.parent.mkdir(parents=True, exist_ok=True)
    args.out.write_text(json.dumps(output, indent=2, allow_nan=False) + "\n", encoding="utf-8")
    for mode, result in output["result"].items():
        print(mode, round(result["points"], 6), result["choices"])


if __name__ == "__main__":
    main()
