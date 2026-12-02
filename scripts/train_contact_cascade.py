#!/usr/bin/env python3
"""Compare learned and heuristic screening before extending a game forecast."""

import argparse
import hashlib
import json
from dataclasses import replace
from pathlib import Path
from statistics import mean

import numpy as np

import train_contact_interactions as interactions
import train_contact_pairwise as pairwise
import train_contact_phase as phase
import train_contact_trajectory as trajectory


EARLY = 80
FINAL = 160
LIMIT = 2
EARLY_INDEX = trajectory.CHECKPOINTS.index(EARLY)
WIDTH = interactions.WIDTH + 6 * (EARLY_INDEX + 1)
POLICIES = ("all-160", "fixed-two", "static-two", "heuristic-80-two", "learned-80-two", "distilled-80-two")


def state_key(state):
    return state.family, state.seed, state.deployment, state.opponent, state.side


def early_features(states, traces):
    static, full = trajectory.expand_states(states, traces)
    early, distilled = [], []
    for ordinary, state in zip(static, full, strict=True):
        measured = traces[state_key(state)]
        control = measured[phase.BASE][-1][-1]
        options = {action: (features[:WIDTH], gain, utility) for action, (features, gain, utility) in state.options.items()}
        teacher = {action: (features, 0.5 * (gain + np.tanh((measured[action][-1][-1] - control) / 160)), utility)
                   for action, (features, gain, utility) in options.items()}
        early.append(replace(ordinary, options=options))
        distilled.append(replace(ordinary, options=teacher))
    return static, early, distilled


def ml_rank(options, weights, limit=LIMIT):
    return sorted(options, key=lambda action: (
        -sum(x * w for x, w in zip(options[action][0], weights, strict=True)), action))[:limit]


def fixed_rank(options, limit=LIMIT):
    return sorted(options, key=lambda action: (3 * (action[1] + action[2]) + (1, 0, 2)[action[0]], action))[:limit]


def evaluate(static, early, traces, folds, weights):
    results = {name: {} for name in POLICIES}
    for index, (fold, training_mask) in enumerate(folds.items()):
        if fold == "full":
            continue
        split, label = fold.split("/", 1)
        static_weights, early_weights, distilled_weights = (model[index] for model in weights)
        for ordinary, short, used_for_fit in zip(static, early, training_mask, strict=True):
            if used_for_fit:
                continue
            measured = traces[state_key(ordinary)]
            all_options = ordinary.options
            fixed = fixed_rank(all_options)
            static_rank = ml_rank(all_options, static_weights)
            heuristic_rank = sorted(all_options, key=lambda action: (-measured[action][EARLY_INDEX][-1], action))[:LIMIT]
            shortlists = (all_options, fixed, static_rank, heuristic_rank, ml_rank(short.options, early_weights),
                          ml_rank(short.options, distilled_weights))
            for name, shortlist in zip(POLICIES, shortlists, strict=True):
                best = trajectory.heuristic_choice(shortlist, measured)
                gain = 0 if best is None else all_options[best][1]
                oracle = max([0, *(all_options[action][1] for action in shortlist)])
                if not all_options:
                    forecast_ticks = 0
                elif name in ("all-160", "fixed-two", "static-two"):
                    forecast_ticks = (1 + len(shortlist)) * FINAL
                else:
                    forecast_ticks = FINAL + len(all_options) * EARLY + len(shortlist) * (FINAL - EARLY)
                results[name].setdefault(split, []).append(dict(
                    held_out=label, family=ordinary.family, seed=ordinary.seed, deployment=ordinary.deployment,
                    opponent=ordinary.opponent, side=ordinary.side, baseline=ordinary.baseline, gain=gain, action=best,
                    oracle=oracle, planned_forecast_ticks=forecast_ticks, shortlist=list(shortlist)))
    return results


def summarize_selection(rows):
    report = phase.summarize(rows)
    report["oracle"] = report["baseline"] + mean(row["oracle"] for row in rows)
    report["planned_forecast_ticks"] = sum(row["planned_forecast_ticks"] for row in rows)
    return report


def summarize_by(rows, field):
    return {key: summarize_selection([row for row in rows if row[field] == key])
            for key in sorted({row[field] for row in rows})}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--holdout", type=Path)
    parser.add_argument("--benchmark-cuda", action="store_true")
    parser.add_argument("indices", type=Path, nargs="+")
    args = parser.parse_args()
    states, traces = trajectory.load_states(args.indices)
    static, early, distilled = early_features(states, traces)
    if args.holdout:
        held, held_traces = trajectory.load_states([args.holdout])
        if {state.seed for state in held} & {state.seed for state in states}:
            raise ValueError("Training and holdout map seeds overlap")
        held_static, held_early, _ = early_features(held, held_traces)
    folds = trajectory.fitting_folds(states)
    batch_sets = (interactions.regularized_batches(pairwise.build_batches(static, folds)),
                  trajectory.fit_preview_batches(early, folds, WIDTH), trajectory.fit_preview_batches(distilled, folds, WIDTH))
    fits = [phase.fit_device(tuple(batches), len(folds), args.benchmark_cuda) for batches in batch_sets]
    weights = [model["shared"] for model, _ in fits]
    results = evaluate(static, early, traces, folds, weights)
    summary = {name: {fold: {**summarize_selection(rows), "by_fold": summarize_by(rows, "held_out")}
                      for fold, rows in groups.items()} for name, groups in results.items()}
    args.out.mkdir(parents=True, exist_ok=True)
    weight_names = ("static", "learned-80", "distilled-80")
    weight_hashes = {}
    for name, bank in zip(weight_names, weights, strict=True):
        path = args.out / f"{name}.txt"
        path.write_text(",".join(map(str, bank[0])), encoding="ascii")
        weight_hashes[name] = hashlib.sha256(path.read_bytes()).hexdigest()
    report = dict(states=len(states), labels=sum(len(state.options) for state in states), models=summary,
                  timing=dict(zip(weight_names, (timing for _, timing in fits), strict=True)), weights_sha256=weight_hashes,
                  index_sha256={str(path): hashlib.sha256(path.read_bytes()).hexdigest() for path in args.indices})
    if args.holdout:
        masks = {"independent/holdout": np.zeros(len(held), dtype=bool)}
        held_results = evaluate(held_static, held_early, held_traces, masks, [bank[:1] for bank in weights])
        report["holdout"] = dict(states=len(held), sha256=hashlib.sha256(args.holdout.read_bytes()).hexdigest(),
                                 models={name: {"total": summarize_selection(groups["independent"]),
                                                "by_family": summarize_by(groups["independent"], "family"),
                                                "by_opponent": summarize_by(groups["independent"], "opponent")}
                                         for name, groups in held_results.items()})
        for name, groups in held_results.items():
            results[name].update(groups)
    (args.out / "fit-index.json").write_text(json.dumps(dict(**report, predictions=results), indent=2), encoding="utf-8")
    print(json.dumps({"timing": report["timing"], "states": report["states"], "points": {
        name: {split: row["points"] for split, row in groups.items()} for name, groups in summary.items()}}), flush=True)


if __name__ == "__main__":
    main()
