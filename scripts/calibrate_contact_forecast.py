#!/usr/bin/env python3
"""Fit terminal RTS Vox outcome forecasts from existing rollout checkpoints."""

import argparse
import hashlib
import json
from itertools import combinations
from pathlib import Path
from statistics import mean

import numpy as np

from contact_exchange_features import exchange_features, load_exchange
import train_contact_expected_pair as contact


MIN_CHANGE = .10
ORDINARY_FEATURES = 22
MODEL_NAMES = ("heuristic", "calibrated-veto", "calibrated-choice")


def features(trace):
    values = [1.0]
    for win, alive, rival_alive, armed, rival_armed, damage, rival_damage, score in trace:
        values.extend((win, (alive - rival_alive) / 4, armed / 4, rival_armed / 4, damage, rival_damage,
                       max(-1, min(1, score / 800))))
    return np.array(values)


def terminal_forecast(trace, inputs, weights):
    win, _, _, armed, rival_armed, *_ = trace[-1]
    if min(armed, rival_armed) == 0:
        return win
    return float(np.clip(inputs @ weights / contact.phase.WEIGHT_SCALE, -1, 1))


def prepare(states, traces, exchanges=None):
    rows = []
    for state in states:
        key = contact.cascade.state_key(state)
        measured = traces[key]
        outcomes = {action: state.baseline + 2 * row[1] for action, row in state.options.items()}
        outcomes[contact.phase.BASE] = state.baseline
        observed_exchange = exchanges[key] if exchanges is not None else {}
        if exchanges is not None and observed_exchange.keys() != measured.keys():
            raise ValueError(f"Exchange observations disagree with forecast actions in {key}")
        rows.append({action: (trace, np.concatenate((features(trace), exchange_features(observed_exchange.get(action)))),
                              outcomes[action]) for action, trace in measured.items()})
    return rows


def pairwise_examples(actions):
    transformed = []
    for trace, inputs, win in actions.values():
        active = min(trace[-1][3:5]) > 0
        # A terminated branch has a known contribution and no coefficients.
        transformed.append((inputs if active else np.zeros_like(inputs),
                            win if active else win - trace[-1][0], active))
    return [(left - right, win - other_win)
            for (left, win, active), (right, other_win, other_active) in combinations(transformed, 2)
            if active or other_active]


def fit(rows, folds, benchmark_cuda, paired=False):
    examples = []
    for index, actions in enumerate(rows):
        samples = pairwise_examples(actions) if paired else [
            (inputs, win) for trace, inputs, win in actions.values() if min(trace[-1][3:5]) > 0]
        examples.extend((index, inputs, win, 1 / len(samples)) for inputs, win in samples)
    if not examples:
        raise ValueError("Calibration needs examples still active at the last checkpoint")
    indices = np.array([row[0] for row in examples])
    inputs = np.stack([row[1] for row in examples])
    wins = np.array([row[2] for row in examples])
    mass = np.array([row[3] for row in examples])
    sample_weights = np.stack([mask[indices] * mass for mask in folds.values()])
    penalty = np.diag([.25] + [.75] * (ORDINARY_FEATURES - 1) + [1.5] * (inputs.shape[1] - ORDINARY_FEATURES))
    (bank,), timing = contact.shortlist.fit([(inputs, sample_weights, wins, penalty)], benchmark_cuda)
    sample_count = "training_pairs" if paired else "active_examples"
    return bank, {**timing, sample_count: len(examples)}


def rejudge(orders, short_pick, legacy, predictions):
    if short_pick is None:
        return legacy, legacy
    base = predictions[contact.phase.BASE]
    veto = None if predictions[short_pick] <= base - MIN_CHANGE else legacy
    alternative = min(orders, key=lambda action: (-predictions[action], action))
    choose = alternative if predictions[alternative] >= base + MIN_CHANGE else None
    return veto, choose


def evaluate(states, measurements, traces, extended, folds, bank, rank_weights):
    results = {name: {} for name in MODEL_NAMES}
    forecast_errors = {}
    for (fold, mask), weights in zip(folds.items(), bank, strict=True):
        if fold == "full":
            continue
        split, label = fold.split("/", 1)
        for state, actions, trained in zip(states, measurements, mask, strict=True):
            if trained:
                continue
            key = contact.cascade.state_key(state)
            short = traces[key]
            orders = contact.cascade.ml_rank(state.options, rank_weights, limit=3)
            first = contact.trajectory.heuristic_choice(orders, short)
            original = contact.select_action(orders, short, extended.get(key))
            contenders = [contact.phase.BASE, *orders]
            estimates = {action: terminal_forecast(*actions[action][:2], weights) for action in contenders}
            pending = [action for action in contenders if min(short[action][-1][3:5]) > 0]
            if pending:
                # Weight battles equally even if they have different numbers of active branches.
                calibrated_mse = mean((estimates[action] - actions[action][2]) ** 2 for action in pending)
                raw_mse = mean((short[action][-1][0] - actions[action][2]) ** 2 for action in pending)
                forecast_errors.setdefault(split, []).append((calibrated_mse, raw_mse))
            choices = (original, *rejudge(orders, first, original, estimates))
            for name, choice in zip(MODEL_NAMES, choices, strict=True):
                actual = choice or contact.phase.BASE
                gain = 0 if choice is None else state.options[choice][1]
                results[name].setdefault(split, []).append(dict(
                    held_out=label, family=state.family, seed=state.seed, deployment=state.deployment,
                    opponent=state.opponent, side=state.side, baseline=state.baseline, gain=gain, action=choice,
                    changed=choice != original, estimate=estimates[actual], control_estimate=estimates[contact.phase.BASE],
                    observed=actions[actual][2], raw_estimate=short[actual][-1][0],
                    active_at_160=min(short[actual][-1][3:5]) > 0))
    return results, {split: dict(states=len(rows), calibrated_mse=mean(value[0] for value in rows),
                                 raw_mse=mean(value[1] for value in rows)) for split, rows in forecast_errors.items()}


def summarize(results):
    report = {}
    for name, splits in results.items():
        report[name] = {}
        for split, rows in splits.items():
            outcome = contact.phase.summarize(rows)
            outcome["changed"] = sum(row["changed"] for row in rows)
            outcome["by_family"] = {family: contact.phase.summarize([r for r in rows if r["family"] == family])["points"]
                                    for family in sorted({row["family"] for row in rows})}
            active = [row for row in rows if row["active_at_160"]]
            outcome["active_predictions"] = len(active)
            outcome["nonterminal_mae"] = mean(abs(row["estimate"] - row["observed"]) for row in active) if active else None
            outcome["raw_nonterminal_mae"] = mean(abs(row["raw_estimate"] - row["observed"]) for row in active) if active else None
            report[name][split] = outcome
    return report


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--diagnostic", type=Path, action="append", default=[])
    parser.add_argument("--prior", type=Path, required=True)
    parser.add_argument("--exchange", action="store_true")
    parser.add_argument("--paired", action="store_true", help="fit differences between orders in the same battle")
    parser.add_argument("--benchmark-cuda", action="store_true")
    parser.add_argument("indices", type=Path, nargs="+")
    args = parser.parse_args()
    states, traces, extended = contact.read_states(args.indices, True)
    rank_weights = [int(value) for value in args.prior.read_text(encoding="ascii").strip().split(",")]
    if len(rank_weights) != contact.interactions.WIDTH:
        raise ValueError("Expected the frozen 90-coefficient shortlist")
    folds = contact.trajectory.fitting_folds(states)
    groups = np.array([state.seed % 4 for state in states])
    folds.update({f"seed-group/{group}": groups != group for group in sorted(set(groups))})
    rows = prepare(states, traces, load_exchange(args.indices) if args.exchange else None)
    bank, timing = fit(rows, folds, args.benchmark_cuda, args.paired)
    results, forecast_errors = evaluate(states, rows, traces, extended, folds, bank, rank_weights)
    for index in args.diagnostic:
        held, measured, long = contact.read_states([index], True)
        if {state.seed for state in held} & {state.seed for state in states}:
            raise ValueError(f"Training and diagnostic map seeds overlap in {index}")
        split = "diagnostic-" + "-".join(sorted({state.cohort for state in held}))
        if split in results[MODEL_NAMES[0]]:
            raise ValueError(f"Repeated diagnostic group {split}")
        test = {f"{split}/holdout": np.zeros(len(held), dtype=bool)}
        observations = load_exchange([index]) if args.exchange else None
        active, errors = evaluate(held, prepare(held, measured, observations), measured, long, test, bank[:1], rank_weights)
        forecast_errors.update(errors)
        for name, reports in active.items():
            results[name].update(reports)

    args.out.mkdir(parents=True, exist_ok=True)
    coefficients = bank[0]
    if max(map(abs, coefficients)) > 1_000_000:
        raise ValueError("Calibration weights are out of range")
    path = args.out / "calibration.txt"
    path.write_text(",".join(map(str, coefficients)), encoding="ascii")
    report = dict(states=len(states), timing=timing, exchange=args.exchange, paired=args.paired, coefficients=coefficients,
                  forecast_errors=forecast_errors, models=summarize(results),
                  digests={str(file): hashlib.sha256(file.read_bytes()).hexdigest()
                           for file in [args.prior, *args.indices, *args.diagnostic, path]})
    (args.out / "fit-index.json").write_text(json.dumps(dict(**report, predictions=results), indent=2), encoding="utf-8")
    print(json.dumps({name: {split: row["points"] for split, row in groups.items()}
                      for name, groups in report["models"].items()}), flush=True)


if __name__ == "__main__":
    main()
