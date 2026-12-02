#!/usr/bin/env python3
"""Fit and evaluate the value of changing an RTS opening before contact."""

import argparse
import csv
import json
from collections import Counter, defaultdict
from pathlib import Path
from statistics import mean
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


def fit_cohorts(pool, jobs, device):
    import numpy as np

    samples = [(key, inputs(row, choices["base"]), row[3] - choices["base"][3], 1 / (len(choices) - 1))
               for key, choices in pool.items() for plan, row in choices.items() if plan != "base"]
    if not samples or not jobs:
        return {job: np.zeros(INPUTS, dtype=np.int32) for job in jobs}
    keys, values, labels, influences = zip(*samples)
    matrix = np.asarray(values)
    early_matrix = matrix.copy()
    horizons = len(OFFSETS)
    early_matrix[:, 1:horizons] = 0
    early_matrix[:, horizons + 1:2 * horizons] = 0
    groups = {split: np.array([group_of(key, split) for key in keys]) for split in ("seed", "family")}
    features = np.stack([early_matrix if early else matrix for _, _, early in jobs])
    masks = np.stack([groups[split] != held if split else np.ones(len(keys), dtype=bool)
                      for split, held, _ in jobs])
    influence = (masks * np.asarray(influences))[:, None, :]
    labels = np.asarray(labels)[None, :, None]
    penalty = 0.8 * np.eye(INPUTS)
    if device == "cuda":
        import torch

        if not torch.cuda.is_available():
            raise RuntimeError("CUDA training requires PyTorch with an available CUDA device")
        x, y, w, reg = (torch.from_numpy(a).to("cuda") for a in (features, labels, influence, penalty))
        weighted = x.transpose(-2, -1) * w
        fitted = torch.linalg.solve(weighted @ x + reg, weighted @ y)
        fitted = (fitted * SCALE).round().to(torch.int32).cpu().numpy()
    else:
        weighted = features.transpose(0, 2, 1) * influence
        fitted = np.linalg.solve(weighted @ features + penalty, weighted @ labels)
        fitted = np.rint(fitted * SCALE).astype(np.int32)
    return dict(zip(jobs, fitted[:, :, 0], strict=True))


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


def shortlist(choices, weights, limit):
    base = choices["base"]
    candidates = [plan for plan in choices if plan not in {"base", "stop-opening"}]
    candidates.sort(key=lambda plan: float(inputs(choices[plan], base) @ weights), reverse=True)
    keep = {"base", "stop-opening", *candidates[:limit]}
    return {plan: row for plan, row in choices.items() if plan in keep}


def shortlist_pick(choices, scout, limit, rank, expand_below, min_physical_gain=None):
    if expand_below is not None and choices["base"][0][-1] <= expand_below:
        return pick(choices, lambda row, base: row[0][-1] - base[0][-1], SHORT_MARGIN)
    candidates = shortlist(choices, scout, limit)
    if min_physical_gain is not None:
        reference = choices["base"][0][-1]
        candidates = {name: row for name, row in candidates.items()
                      if name == "base" or row[0][-1] - reference >= min_physical_gain}
    return pick(candidates, rank, MIN_GAIN)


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
    parser.add_argument("--scout-out", type=Path)
    parser.add_argument("--shortlist-size", type=int, choices=range(1, 5), default=2)
    parser.add_argument("--expand-below", type=int)
    parser.add_argument("--min-physical-gain", type=int)
    parser.add_argument("--device", choices=("cpu", "cuda"), default="cpu")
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
    groups = {split: sorted({group_of(key, split) for key in frames}) for split in ("seed", "family")}
    groups = {split: groups for split, groups in groups.items() if len(groups) > 1}
    jobs = [(split, held, early) for split, groups in groups.items() for held in groups
            for early in ((False, True) if args.scout_out else (False,))]
    if args.train_all:
        jobs.append((None, None, False))
    if args.scout_out:
        jobs.append((None, None, True))
    start = perf_counter()
    trained = fit_cohorts(pool, jobs, args.device)
    elapsed = 1000 * (perf_counter() - start)
    for split, held_groups in groups.items():
        selected, selected_short = {}, {}
        for held_out in held_groups:
            weights = trained[split, held_out, False]
            if args.weights_dir:
                write_weights(args.weights_dir / f"weights-{split}-{held_out}.txt", weights)
            rank = lambda row, base: float(inputs(row, base) @ weights) / SCALE
            evaluate = {key: plans for key, plans in frames.items() if group_of(key, split) == held_out}
            selected.update((key, pick(plans, rank, MIN_GAIN)) for key, plans in evaluate.items())
            if args.scout_out:
                scout = trained[split, held_out, True]
                if args.weights_dir:
                    write_weights(args.weights_dir / f"scout-{split}-{held_out}.txt", scout)
                selected_short.update((key, shortlist_pick(plans, scout, args.shortlist_size, rank,
                                                           args.expand_below, args.min_physical_gain))
                                      for key, plans in evaluate.items())
        choices[f"learn_{split}"] = selected
        if args.scout_out:
            choices[f"shortlist_{split}"] = selected_short
    if args.train_all:
        write_weights(args.train_all, trained[None, None, False])
    if args.scout_out:
        write_weights(args.scout_out, trained[None, None, True])
    output = {
        "training_pool_states": len(pool), "states": len(frames), "branches": sum(map(len, frames.values())),
        "training": {"device": args.device, "milliseconds": elapsed, "models": len(jobs)},
        "shortlist_expand_below": args.expand_below,
        "shortlist_min_physical_gain": args.min_physical_gain,
        "result": {mode: report_policy(frames, selected) for mode, selected in choices.items()},
    }
    args.out.parent.mkdir(parents=True, exist_ok=True)
    args.out.write_text(json.dumps(output, indent=2, allow_nan=False) + "\n", encoding="utf-8")
    for mode, result in output["result"].items():
        print(mode, round(result["points"], 6), result["choices"])


if __name__ == "__main__":
    main()
