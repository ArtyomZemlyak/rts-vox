#!/usr/bin/env python3
"""Learn whether to edit the current RTS contact order or wait for the next window."""

import argparse
import json
from pathlib import Path
from statistics import mean, median
from time import perf_counter

import numpy as np

from train_contact_phase import FEATURE_SCALE, WEIGHT_SCALE, choose, load_states


def identity(state):
    return state.family, state.seed, state.deployment, state.opponent, state.side


def value(option):
    _, gain, utility = option
    return gain + .10 * utility


def fit(states, width, solve, offsets=None):
    inputs = []
    targets = []
    sample_weights = []
    for state in states:
        wait = offsets[identity(state)] if offsets is not None else 0
        for option in state.options.values():
            inputs.append(option[0])
            targets.append(value(option) - wait)
            sample_weights.append(1 / len(state.options))
    if not inputs:
        return [0] * width
    x = np.asarray(inputs, dtype=float) / FEATURE_SCALE
    weighted = x.T * sample_weights
    coefficients = solve(weighted @ x + .75 * np.eye(width), weighted @ np.asarray(targets))
    return np.rint(coefficients * WEIGHT_SCALE).astype(int).tolist()


def predict(state, weights):
    action = choose(state.options, weights)
    return action, state.options[action] if action is not None else ((), 0, 0)


def train(early, late, width, solve):
    groups = sorted({state.family for state in early})
    if len(groups) < 3:
        raise ValueError("Training needs three families to cross-fit the waiting value")
    plain = fit(early, width, solve)
    after_wait = fit(late, width, solve)
    early_offsets = {}
    for group in groups:
        weights = fit([state for state in late if state.family != group], width, solve)
        for state in late:
            if state.family == group:
                _, chosen = predict(state, weights)
                early_offsets[identity(state)] = value(chosen)
    return dict(early=plain, late=after_wait, staged=fit(early, width, solve, early_offsets))


def evaluate(early, late, width, solve):
    models = train(early, late, width, solve)
    rows = []
    for group in sorted({state.family for state in early}):
        block = train([state for state in early if state.family != group],
                      [state for state in late if state.family != group], width, solve)
        for before, after in zip(early, late, strict=True):
            if before.family != group:
                continue
            direct, direct_result = predict(before, block["early"])
            delayed, delayed_result = predict(after, block["late"])
            staged, staged_result = predict(before, block["staged"])
            points = (before.baseline + 1) / 2
            rows.append(dict(family=before.family, seed=before.seed, opponent=before.opponent, side=before.side,
                             baseline=points, early=points + direct_result[1], late=points + delayed_result[1],
                             retry=points + (direct_result[1] if direct is not None else delayed_result[1]),
                             staged=points + (staged_result[1] if staged is not None else delayed_result[1]),
                             early_action=direct, delayed_action=delayed, staged_action=staged))
    return models, rows


def measured(early, late, width, use_gpu):
    def run(solver):
        return evaluate(early, late, width, solver)

    cpu = run(np.linalg.solve)
    timing = dict(device="cpu")
    if not use_gpu:
        return cpu, timing
    import torch

    if not torch.cuda.is_available():
        return cpu, timing

    def cuda(matrix, targets):
        return torch.linalg.solve(torch.from_numpy(matrix).to("cuda"), torch.from_numpy(targets).to("cuda")).cpu().numpy()

    gpu = run(cuda)
    medians = {}
    for name, solver in (("cpu", np.linalg.solve), ("cuda", cuda)):
        elapsed = []
        for _ in range(10):
            start = perf_counter()
            run(solver)
            elapsed.append((perf_counter() - start) * 1000)
        medians[name] = median(elapsed)
    timing.update(warmed_median_ms=medians, coefficient_parity=cpu == gpu)
    if cpu == gpu and medians["cuda"] < medians["cpu"]:
        return gpu, dict(timing, device="cuda")
    return cpu, timing


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--benchmark-cuda", action="store_true")
    parser.add_argument("early", type=Path)
    parser.add_argument("late", type=Path)
    args = parser.parse_args()
    early = sorted(load_states([args.early]), key=identity)
    late = sorted(load_states([args.late]), key=identity)
    if [(identity(s), s.baseline) for s in early] != [(identity(s), s.baseline) for s in late]:
        raise ValueError("Early and late tables must describe the same paired battles")
    widths = {len(row[0]) for state in early + late for row in state.options.values()}
    if len(widths) != 1:
        raise ValueError("Both decisions must use the same features")
    (models, rows), timing = measured(early, late, widths.pop(), args.benchmark_cuda)
    args.out.mkdir(parents=True, exist_ok=True)
    for name, weights in models.items():
        assert all(abs(weight) <= 1_000_000 for weight in weights)
        (args.out / f"{name}.txt").write_text(",".join(map(str, weights)), encoding="ascii")
    points = {arm: mean(row[arm] for row in rows) for arm in ("baseline", "early", "late", "retry", "staged")}
    report = dict(states=len(rows), points=points, timing=timing)
    (args.out / "fit-index.json").write_text(json.dumps(dict(**report, predictions=rows), indent=2), encoding="utf-8")
    print(json.dumps(report), flush=True)


if __name__ == "__main__":
    main()
