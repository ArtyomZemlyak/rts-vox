#!/usr/bin/env python3
"""Fit and compare quantized late-contact policies from complete paired labels."""

import argparse
import csv
import hashlib
import json
import math
from collections import Counter
from dataclasses import dataclass
from pathlib import Path
from statistics import mean, median
from time import perf_counter

import numpy as np

from train_joint_actions import FEATURE_COUNT, FEATURE_SCALE, THRESHOLD, WEIGHT_SCALE


KINDS = ("target", "route", "joint")
BASE = (3, 0, 0)
POLICIES = ("shared", "split", "split-regret")
CONTEXT_FEATURE_COUNT = FEATURE_COUNT + 23


@dataclass(frozen=True)
class State:
    cohort: str
    family: str
    seed: int
    deployment: str
    opponent: str
    side: str
    baseline: int
    options: dict


def load_states(indices):
    states = []
    seen = set()
    cohorts = set()
    widths = set()
    for path in indices:
        index = json.loads(path.read_bytes())
        earliest = 0 if index.get("decision_stage") == "first-sight" else 1
        width = index.get("feature_count", FEATURE_COUNT)
        widths.add(width)
        if width not in (FEATURE_COUNT, CONTEXT_FEATURE_COUNT) or len(widths) > 1:
            raise ValueError(f"Unsupported or inconsistent feature width in {path}")
        cohort = index["cohort"]
        if cohort in cohorts:
            raise ValueError(f"Repeated cohort {cohort}")
        cohorts.add(cohort)
        for case in index["cases"]:
            family, seed, deployment, opponent = (case[k] for k in ("family", "seed", "deployment", "opponent"))
            table = path.parent / case["table"]
            if hashlib.sha256(table.read_bytes()).hexdigest() != case["sha256"]:
                raise ValueError(f"Label digest mismatch in {table}")
            prefix = "approach" if deployment == "approach" else "generated"
            arena = f"{prefix}_{family}_{seed}_00"
            groups = {"Allied": {}, "Enemy": {}}
            with table.open(newline="", encoding="utf-8") as file:
                for row in csv.DictReader(file, delimiter="\t"):
                    key = tuple(json.loads(row["action"]))
                    inputs, tick, win, score = (json.loads(row["features"]), int(row["tick"]),
                                                int(row["win"]), float(row["score"]))
                    if (row["arena"] != arena or row["side"] not in groups or len(key) != 3
                            or any(type(v) is not int or v < 0 for v in key)
                            or (key != BASE and key[0] >= len(KINDS)) or win not in {-1, 0, 1}
                            or not math.isfinite(score) or len(inputs) != width
                            or any(type(v) is not int or abs(v) > FEATURE_SCALE for v in inputs)):
                        raise ValueError(f"Invalid label in {table}")
                    rows = groups[row["side"]]
                    if key in rows:
                        raise ValueError(f"Repeated action in {table}")
                    rows[key] = tick, win, score, inputs
            for side, rows in groups.items():
                if BASE not in rows or len({row[0] for row in rows.values()}) != 1:
                    raise ValueError(f"Missing control or inconsistent deadline in {table}/{side}")
                tick, baseline, score, _ = rows[BASE]
                identity = family, seed, deployment, opponent, side
                if identity in seen or (tick < earliest and len(rows) > 1):
                    raise ValueError(f"Repeated state or a pre-contact edit in {table}/{side}")
                seen.add(identity)
                options = {key: (row[3], (row[1] - baseline) / 2, math.tanh((row[2] - score) / 400))
                           for key, row in rows.items() if key != BASE}
                states.append(State(cohort, family, seed, deployment, opponent, side, baseline, options))
    if not any(state.options for state in states):
        raise ValueError("Training data contain no accepted alternatives")
    return states


def build_batches(states, folds):
    samples = [(index, action[0], inputs, gain, utility)
               for index, state in enumerate(states) for action, (inputs, gain, utility) in state.options.items()]
    index = np.array([row[0] for row in samples])
    kind = np.array([row[1] for row in samples])
    x = np.array([row[2] for row in samples], dtype=float) / FEATURE_SCALE
    gain = np.array([row[3] for row in samples])
    utility = .10 * np.array([row[4] for row in samples])
    turns = np.array([1 / len(states[i].options) for i in index])
    weights = np.array([mask[index] * turns for mask in folds.values()])
    width = x.shape[1]
    shared = (x, weights, gain + utility, np.eye(width) * .75)
    expanded = np.concatenate([x] + [x * (kind == k)[:, None] for k in range(len(KINDS))], axis=1)
    diagonal = np.diag(np.repeat([.75, 2.5, 2.5, 2.5], width))
    regret = gain + .75 * np.minimum(gain, 0) + utility
    split = (expanded, np.concatenate((weights, weights)),
             np.repeat(np.stack((gain + utility, regret)), len(weights), axis=0), diagonal)
    return shared, split


def solve_cpu(batch):
    x, w, y, penalty = batch
    weighted = x.T * w[:, None, :]
    rhs = (weighted @ y[:, :, None]) if y.ndim == 2 else (weighted @ y)[..., None]
    return np.linalg.solve(weighted @ x + penalty, rhs)[..., 0]


def solve_cuda(batch, torch):
    x, w, y, penalty = (torch.from_numpy(value).to("cuda") for value in batch)
    weighted = x.T * w[:, None, :]
    rhs = (weighted @ y[:, :, None]) if y.ndim == 2 else (weighted @ y)[..., None]
    return torch.linalg.solve(weighted @ x + penalty, rhs)[..., 0].cpu().numpy()


def fit(batches, fold_count, solver):
    shared, split = (solver(batch) for batch in batches)
    split = split.reshape(2, fold_count, len(KINDS) + 1, shared.shape[-1])
    effective = split[:, :, 0:1, :] + split[:, :, 1:, :]
    matrices = shared, effective[0].reshape(fold_count, -1), effective[1].reshape(fold_count, -1)
    return {name: np.rint(matrix * WEIGHT_SCALE).astype(int).tolist()
            for name, matrix in zip(POLICIES, matrices, strict=True)}


def choose(options, weights):
    best = None
    for action, (inputs, _, _) in options.items():
        width = len(inputs)
        offset = 0 if len(weights) == width else width * action[0]
        score = sum(value * coef for value, coef in zip(inputs, weights[offset:offset + width], strict=True))
        combo = -score, action
        if score >= THRESHOLD and (best is None or combo < best):
            best = combo
    return best[1] if best else None


def evaluate(states, models, folds):
    rows = {}
    for name, by_fold in models.items():
        predictions = {}
        for index, (fold, mask) in enumerate(folds.items()):
            if fold == "full":
                continue
            for state, train in zip(states, mask, strict=True):
                if train:
                    continue
                action = choose(state.options, by_fold[index])
                gain = state.options[action][1] if action is not None else 0
                predictions.setdefault(fold.split("/")[0], []).append(dict(
                    family=state.family, seed=state.seed, opponent=state.opponent, side=state.side,
                    deployment=state.deployment, baseline=state.baseline, gain=gain, action=action))
        rows[name] = predictions
    return rows


def summarize(rows):
    base = mean((row["baseline"] + 1) / 2 for row in rows)
    return dict(points=base + mean(row["gain"] for row in rows), baseline=base,
                gains=sum(row["gain"] > 0 for row in rows), losses=sum(row["gain"] < 0 for row in rows),
                actions=dict(Counter(KINDS[row["action"][0]] for row in rows if row["action"] is not None)))


def fit_device(batches, fold_count, benchmark_cuda):
    models = fit(batches, fold_count, solve_cpu)
    timing = dict(device="cpu")
    if not benchmark_cuda:
        return models, timing
    import torch

    if not torch.cuda.is_available():
        return models, timing
    solvers = {"cpu": solve_cpu, "cuda": lambda batch: solve_cuda(batch, torch)}
    gpu_models = fit(batches, fold_count, solvers["cuda"])
    medians = {}
    for name, solver in solvers.items():
        elapsed = []
        for _ in range(20):
            start = perf_counter()
            fit(batches, fold_count, solver)
            elapsed.append((perf_counter() - start) * 1000)
        medians[name] = median(elapsed)
    timing.update(warmed_median_ms=medians, coefficient_parity=gpu_models == models)
    if gpu_models == models and medians["cuda"] < medians["cpu"]:
        return gpu_models, dict(timing, device="cuda")
    return models, timing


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
    report = dict(states=len(states), labels=sum(len(state.options) for state in states), models=summary, timing=timing)
    (args.out / "fit-index.json").write_text(json.dumps(dict(**report, predictions=predictions), indent=2), encoding="utf-8")
    print(json.dumps(report), flush=True)


if __name__ == "__main__":
    main()
