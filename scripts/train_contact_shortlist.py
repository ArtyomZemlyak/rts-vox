#!/usr/bin/env python3
"""Learn which two RTS Vox orders to send to the existing 160-tick forecast."""

import argparse
import hashlib
import json
from dataclasses import replace
from itertools import combinations
from pathlib import Path
from statistics import median
from time import perf_counter

import numpy as np

import train_contact_cascade as cascade
import train_contact_interactions as interactions
import train_contact_pairwise as pairwise
import train_contact_phase as phase
import train_contact_trajectory as trajectory


WEIGHT_NAMES = ("static", "forecast-gated", "direct-pair")
ADAPTIVE = ("static-one", "static-stop-24", "static-stop-48", "static-adaptive-48")
MIXED = ("fixed-two", "gated-first-mixed", "fixed-first-mixed")
MODES = (*WEIGHT_NAMES, *ADAPTIVE, *MIXED)
PAIR_WIDTH = 2 * interactions.WIDTH


def pair_features(left, right):
    # Divide signed sums toward zero to match the native integer scoring format.
    sums = [a + b for a, b in zip(left, right, strict=True)]
    averages = [value // 2 if value >= 0 else -((-value) // 2) for value in sums]
    gaps = [abs(a - b) // 2 for a, b in zip(left, right, strict=True)]
    return averages + gaps


def gated_states(states, traces):
    result = []
    for state in states:
        measured = traces[cascade.state_key(state)]
        options = {action: (features, gain if trajectory.heuristic_choice((action,), measured) else 0, utility)
                   for action, (features, gain, utility) in state.options.items()}
        result.append(replace(state, options=options))
    return result


def pair_rows(states, traces):
    result = []
    for state in states:
        measured = traces[cascade.state_key(state)]
        options = state.options
        pairs = {}
        for orders in combinations(sorted(options), cascade.LIMIT):
            inputs = pair_features(*(options[action][0] for action in orders))
            chosen = trajectory.heuristic_choice(orders, measured)
            gain = 0 if chosen is None else options[chosen][1]
            pairs[orders] = inputs, gain
        result.append(pairs)
    return result


def build_pair_batch(rows, folds):
    examples = [(index, inputs, gain, 1 / len(pairs))
                for index, pairs in enumerate(rows) for inputs, gain in pairs.values()]
    if not examples:
        raise ValueError("Training data contain no multi-order states")
    indices = np.array([row[0] for row in examples])
    features = np.array([row[1] for row in examples], dtype=float) / phase.FEATURE_SCALE
    target = np.array([row[2] for row in examples])
    mass = np.array([row[3] for row in examples])
    weights = np.array([mask[indices] * mass for mask in folds.values()])
    penalty = np.diag([.75] * phase.CONTEXT_FEATURE_COUNT + [2.5] * interactions.COUNT + [4.0] * interactions.WIDTH)
    return features, weights, target, penalty


def fit(batches, benchmark_cuda):
    def run(solver):
        return [np.rint(solver(batch) * phase.WEIGHT_SCALE).astype(int).tolist() for batch in batches]

    weights = run(phase.solve_cpu)
    if not benchmark_cuda:
        return weights, {"device": "cpu"}
    import torch

    if not torch.cuda.is_available():
        return weights, {"device": "cpu"}
    cuda = lambda batch: phase.solve_cuda(batch, torch)
    gpu = run(cuda)
    timings = {}
    for name, solver in (("cpu", phase.solve_cpu), ("cuda", cuda)):
        trials = []
        for _ in range(20):
            start = perf_counter()
            run(solver)
            trials.append((perf_counter() - start) * 1000)
        timings[name] = median(trials)
    parity = gpu == weights
    use_cuda = parity and timings["cuda"] < timings["cpu"]
    return gpu if use_cuda else weights, dict(device="cuda" if use_cuda else "cpu", warmed_median_ms=timings,
                                              coefficient_parity=parity)


def sequential_shortlists(ranking, measured):
    one = ranking[:1]
    two = ranking[:2]
    if not one:
        return (one,) * len(ADAPTIVE)
    first_gain = measured[one[0]][-1][-1] - measured[phase.BASE][-1][-1]
    stop_24 = one if first_gain >= 24 else two
    stop_48 = one if first_gain >= 48 else two
    adaptive = ranking if first_gain < 48 and trajectory.heuristic_choice(two, measured) is None else stop_48
    return one, stop_24, stop_48, adaptive


def mixed_shortlist(first, second):
    return list(dict.fromkeys(first[:1] + second))[:cascade.LIMIT]


def evaluate(states, traces, pair_data, folds, banks):
    result = {name: {} for name in MODES}
    for fold_number, (fold, mask) in enumerate(folds.items()):
        if fold == "full":
            continue
        split, label = fold.split("/", 1)
        ordinary, gated, paired = (bank[fold_number] for bank in banks)
        for state, pairs, used_for_fit in zip(states, pair_data, mask, strict=True):
            if used_for_fit:
                continue
            measured = traces[cascade.state_key(state)]
            options = state.options
            direct = min(pairs, key=lambda actions: (
                -sum(value * coefficient for value, coefficient in zip(pairs[actions][0], paired, strict=True)), actions),
                default=tuple(options))
            ranking = cascade.ml_rank(options, ordinary, limit=3)
            fitted = cascade.ml_rank(options, gated)
            fixed = cascade.fixed_rank(options)
            choices = (ranking[:2], fitted, direct, *sequential_shortlists(ranking, measured), fixed,
                       mixed_shortlist(fitted, fixed), mixed_shortlist(fixed, fitted))
            for name, shortlist in zip(MODES, choices, strict=True):
                action = trajectory.heuristic_choice(shortlist, measured)
                gain = 0 if action is None else options[action][1]
                result[name].setdefault(split, []).append(dict(
                    held_out=label, family=state.family, seed=state.seed, deployment=state.deployment, opponent=state.opponent,
                    side=state.side, baseline=state.baseline, gain=gain, action=action, shortlist=list(shortlist),
                    oracle=max([0, *(options[item][1] for item in shortlist)]),
                    planned_forecast_ticks=(1 + len(shortlist)) * cascade.FINAL if shortlist else 0))
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--holdout", type=Path)
    parser.add_argument("--benchmark-cuda", action="store_true")
    parser.add_argument("indices", type=Path, nargs="+")
    args = parser.parse_args()
    original, traces = trajectory.load_states(args.indices)
    states, _ = trajectory.expand_states(original, traces)
    if args.holdout:
        held, held_traces = trajectory.load_states([args.holdout])
        if {state.seed for state in held} & {state.seed for state in states}:
            raise ValueError("Training and holdout map seeds overlap")
        held, _ = trajectory.expand_states(held, held_traces)
    folds = trajectory.fitting_folds(states)
    rows = pair_rows(states, traces)
    single = (states, gated_states(states, traces))
    batches = [next(interactions.regularized_batches(pairwise.build_batches(group, folds))) for group in single]
    batches.append(build_pair_batch(rows, folds))
    weights, timing = fit(batches, args.benchmark_cuda)
    predictions = evaluate(states, traces, rows, folds, weights)
    summary = {name: {fold: {**cascade.summarize_selection(values), "by_fold": cascade.summarize_by(values, "held_out")}
                      for fold, values in groups.items()} for name, groups in predictions.items()}
    args.out.mkdir(parents=True, exist_ok=True)
    hashes = {}
    for name, bank in zip(WEIGHT_NAMES, weights, strict=True):
        coeff = bank[0]
        assert len(coeff) == (PAIR_WIDTH if name == "direct-pair" else interactions.WIDTH)
        assert all(abs(value) <= 1_000_000 for value in coeff)
        path = args.out / f"{name}.txt"
        path.write_text(",".join(map(str, coeff)), encoding="ascii")
        hashes[name] = hashlib.sha256(path.read_bytes()).hexdigest()
    report = dict(states=len(states), pairs=sum(map(len, rows)), models=summary, timing=timing, weights_sha256=hashes,
                  index_sha256={str(path): hashlib.sha256(path.read_bytes()).hexdigest() for path in args.indices})
    if args.holdout:
        masks = {"independent/holdout": np.zeros(len(held), dtype=bool)}
        held_rows = evaluate(held, held_traces, pair_rows(held, held_traces), masks, [bank[:1] for bank in weights])
        report["holdout"] = dict(states=len(held), sha256=hashlib.sha256(args.holdout.read_bytes()).hexdigest(),
                                 models={name: {"total": cascade.summarize_selection(groups["independent"]),
                                                "by_family": cascade.summarize_by(groups["independent"], "family"),
                                                "by_opponent": cascade.summarize_by(groups["independent"], "opponent")}
                                         for name, groups in held_rows.items()})
        for name, groups in held_rows.items():
            predictions[name].update(groups)
    (args.out / "fit-index.json").write_text(json.dumps(dict(**report, predictions=predictions), indent=2), encoding="utf-8")
    print(json.dumps({"timing": timing, "pairs": report["pairs"], "points": {
        name: {split: row["points"] for split, row in groups.items()} for name, groups in summary.items()}}), flush=True)


if __name__ == "__main__":
    main()
