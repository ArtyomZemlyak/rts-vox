#!/usr/bin/env python3
"""Fit an RTS shortlist for a retry at the next contact decision."""

import argparse
import hashlib
import json
from dataclasses import replace
from pathlib import Path

import numpy as np

import train_contact_expected_pair as forecast


LIMIT = 3
ANCHOR_STRENGTH = 3.0


def training_states(states, traces, extended):
    rows = []
    for state in states:
        key = forecast.cascade.state_key(state)
        options = {}
        for action, (features, gain, utility) in state.options.items():
            eligible = forecast.select_action((action,), traces[key], extended.get(key))
            options[action] = features, gain if eligible else 0.0, utility
        rows.append(replace(state, options=options))
    return rows


def fit(states, traces, extended, folds, prior, benchmark_cuda):
    labels = training_states(states, traces, extended)
    batch = next(forecast.interactions.regularized_batches(forecast.pairwise.build_batches(labels, folds)))
    features, mass, targets, penalty = batch
    centered = targets - features @ (np.array(prior) / forecast.phase.WEIGHT_SCALE)
    (correction,), timing = forecast.shortlist.fit([(features, mass, centered, penalty * ANCHOR_STRENGTH)], benchmark_cuda)
    return [[base + offset for base, offset in zip(prior, delta, strict=True)] for delta in correction], timing


def select(state, traces, extended, weights):
    orders = (forecast.cascade.fixed_rank(state.options, LIMIT) if weights is None
              else forecast.cascade.ml_rank(state.options, weights, LIMIT))
    key = forecast.cascade.state_key(state)
    action = forecast.select_action(orders, traces[key], extended.get(key))
    return action, 0.0 if action is None else state.options[action][1]


def evaluate(first, late, folds, prior, bank, opening_bank=None):
    early_states, early_traces, early_long = first
    later_states, later_traces, later_long = late
    results = {}
    for index, ((fold, mask), learned) in enumerate(zip(folds.items(), bank, strict=True)):
        if fold == "full":
            continue
        split, label = fold.split("/", 1)
        policies = {"fixed": ("prior", "fixed"), "early-weights": ("prior", "prior"),
                    "delayed-weights": ("prior", "fit")}
        if opening_bank is not None:
            policies.update({"opening-weights": ("fit", "prior"), "separate-weights": ("fit", "fit")})
        for before, after, seen in zip(early_states, later_states, mask, strict=True):
            if seen:
                continue
            opening = {"prior": select(before, early_traces, early_long, prior)}
            if opening_bank is not None:
                opening["fit"] = select(before, early_traces, early_long, opening_bank[index])
            contact = {name: select(after, later_traces, later_long, weights)
                       for name, weights in (("fixed", None), ("prior", prior), ("fit", learned))}
            for name, (early, late) in policies.items():
                action, early_gain = opening[early]
                late_action, late_gain = contact[late]
                results.setdefault(name, {}).setdefault(split, []).append(dict(
                    held_out=label, family=before.family, seed=before.seed, deployment=before.deployment,
                    opponent=before.opponent, side=before.side, baseline=before.baseline,
                    early_action=action, early_gain=early_gain, delayed_action=late_action, late_gain=late_gain,
                    action=action if action is not None else late_action, gain=early_gain if action is not None else late_gain,
                    oracle=max([0, *(row[1] for row in after.options.values())])))
    return results


def summarize(results):
    reports = {}
    for name, splits in results.items():
        reports[name] = {}
        for split, rows in splits.items():
            report = forecast.phase.summarize(rows)
            report["retry_attempts"] = sum(row["early_action"] is None for row in rows)
            report["opening_only_points"] = np.mean([(row["baseline"] + 1) / 2 + row["early_gain"] for row in rows])
            report["late_only_points"] = np.mean([(row["baseline"] + 1) / 2 + row["late_gain"] for row in rows])
            report["by_family"] = {family: forecast.phase.summarize([row for row in rows if row["family"] == family])["points"]
                                   for family in sorted({row["family"] for row in rows})}
            reports[name][split] = report
    return reports


def read_stage(index):
    states, traces, long = forecast.read_states([index], True)
    states.sort(key=forecast.cascade.state_key)
    if len(long) != len(states):
        raise ValueError(f"{index} needs complete 320-tick forecasts")
    return states, traces, long


def write_weights(path, coefficients):
    if all(value == 0 for value in coefficients) or max(map(abs, coefficients)) > 1_000_000:
        raise ValueError(f"Model weights are out of range for {path.name}")
    path.write_text(",".join(map(str, coefficients)), encoding="ascii")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--benchmark-cuda", action="store_true")
    parser.add_argument("--adapt-first", action="store_true", help="fit separate first-sight and later weights")
    parser.add_argument("first", type=Path)
    parser.add_argument("later", type=Path)
    parser.add_argument("prior", type=Path)
    args = parser.parse_args()
    if args.adapt_first and json.loads(args.first.read_bytes()).get("decision_stage") != "first-sight":
        parser.error("--adapt-first needs first-sight labels")
    first, later = read_stage(args.first), read_stage(args.later)
    for before, after in zip(first[0], later[0], strict=True):
        if (forecast.cascade.state_key(before), before.baseline) != (forecast.cascade.state_key(after), after.baseline):
            raise ValueError("Both decision stages must use the same paired battles")
    prior = list(map(int, args.prior.read_text(encoding="ascii").strip().split(",")))
    if len(prior) != forecast.interactions.WIDTH:
        raise ValueError("Prior must use 90 shared features")
    folds = forecast.trajectory.fitting_folds(later[0])
    groups = np.array([state.seed % 4 for state in later[0]])
    folds.update({f"seed-group/{group}": groups != group for group in sorted(set(groups))})
    bank, timing = fit(*later, folds, prior, args.benchmark_cuda)
    opening_bank, opening_timing = fit(*first, folds, prior, args.benchmark_cuda) if args.adapt_first else (None, None)
    predictions = evaluate(first, later, folds, prior, bank, opening_bank)
    args.out.mkdir(parents=True, exist_ok=True)
    coefficients = bank[0]
    path = args.out / "delayed-weights.txt"
    write_weights(path, coefficients)
    report = dict(states=len(first[0]), timing=timing, coefficients=coefficients, models=summarize(predictions),
                  digests={str(file): hashlib.sha256(file.read_bytes()).hexdigest()
                           for file in (args.first, args.later, args.prior, path)})
    if opening_bank is not None:
        path = args.out / "opening-weights.txt"
        write_weights(path, opening_bank[0])
        report.update(opening_coefficients=opening_bank[0], opening_timing=opening_timing)
        report["digests"][str(path)] = hashlib.sha256(path.read_bytes()).hexdigest()
    (args.out / "fit-index.json").write_text(json.dumps(dict(**report, predictions=predictions), indent=2), encoding="utf-8")
    print(json.dumps({name: {split: [row["points"], row["late_only_points"]] for split, row in groups.items()}
                      for name, groups in report["models"].items()}), flush=True)


if __name__ == "__main__":
    main()
