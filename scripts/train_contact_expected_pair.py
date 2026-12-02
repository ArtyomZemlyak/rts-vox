#!/usr/bin/env python3
"""Fit an RTS Vox shortlist to the outcome after forecasting two orders."""

import argparse
import csv
import hashlib
import json
from itertools import combinations
from pathlib import Path
from statistics import mean, median
from time import perf_counter

import numpy as np

import train_contact_cascade as cascade
import train_contact_interactions as interactions
import train_contact_pairwise as pairwise
import train_contact_phase as phase
import train_contact_shortlist as shortlist
import train_contact_trajectory as trajectory


BASELINE_NAMES = ("fixed-two", "gated-two")
STEPS = 160
TEMPERATURE = .15
LEARNING_RATE = .015
PENALTY = .02


def load_extended_traces(indices, traces):
    extended = {}
    for path in indices:
        index = json.loads(path.read_bytes())
        if index.get("extra_horizon") != 320:
            continue
        for case in index["cases"]:
            scope = tuple(case[field] for field in ("family", "seed", "deployment", "opponent"))
            with (path.parent / case["table"]).open(newline="", encoding="utf-8") as source:
                for row in csv.DictReader(source, delimiter="\t"):
                    key = (*scope, row["side"])
                    action = tuple(json.loads(row["action"]))
                    sample = json.loads(row["forecast_long"])
                    if len(sample) != 8 or not all(np.isfinite(sample)):
                        raise ValueError(f"Invalid 320-tick forecast in {key}/{action}")
                    extended.setdefault(key, {})[action] = [sample]
    for key, actions in extended.items():
        if actions.keys() != traces[key].keys():
            raise ValueError(f"Incomplete 320-tick forecast in {key}")
    return extended


def select_action(orders, short, long):
    # Match the native forecast with early stopping disabled.
    choice = trajectory.heuristic_choice(orders, short)
    if choice is not None or not long or min(short[phase.BASE][-1][3:5]) <= 0:
        return choice
    control = short[phase.BASE][-1][-1]
    margin = trajectory.HEURISTIC_MARGIN
    eligible = [action for action in orders if min(short[action][-1][3:5]) > 0
                and -margin <= short[action][-1][-1] - control < margin]
    return trajectory.heuristic_choice(eligible, long)


def build_batch(states, traces, extended, folds, fixed_first):
    eligible = [i for i, state in enumerate(states) if len(state.options) >= 2]
    if not eligible:
        raise ValueError("No states have at least two valid orders")
    width = max(len(states[i].options) for i in eligible)
    features = np.zeros((len(eligible), width, interactions.WIDTH))
    available = np.zeros((len(eligible), width), dtype=bool)
    rewards = np.zeros((len(eligible), width, width))
    anchors = np.empty(len(eligible), dtype=int)
    families = np.array([states[i].family for i in eligible])
    for row, i in enumerate(eligible):
        state = states[i]
        orders = sorted(state.options)
        key = cascade.state_key(state)
        short, long = traces[key], extended.get(key)
        fixed_orders = cascade.fixed_rank(state.options)
        anchors[row] = orders.index(fixed_orders[0])
        fixed = select_action(fixed_orders, short, long)
        fixed_gain = 0 if fixed is None else state.options[fixed][1]
        for j, action in enumerate(orders):
            features[row, j] = np.asarray(state.options[action][0]) / phase.FEATURE_SCALE
            available[row, j] = True
        for left, right in combinations(range(len(orders)), 2):
            choice = select_action((orders[left], orders[right]), short, long)
            gain = 0 if choice is None else state.options[choice][1]
            rewards[row, left, right] = rewards[row, right, left] = gain - fixed_gain
    mass = np.zeros((len(folds), len(eligible)))
    for row, mask in enumerate(folds.values()):
        training = mask[eligible]
        for family in set(families[training]):
            members = training & (families == family)
            mass[row, members] = 1 / members.sum()
        mass[row] /= max(1, mass[row].sum())
    if fixed_first:
        rows = np.arange(len(eligible))
        available[rows, anchors] = False
        rewards = rewards[rows, anchors]
    return features, available, rewards, mass


def fit_on_device(batch, initial, torch, device):
    features, available, rewards, mass = (torch.from_numpy(value).to(device) for value in batch)
    anchor = torch.as_tensor(initial, dtype=features.dtype, device=device) / phase.WEIGHT_SCALE
    weights = anchor.clone().requires_grad_()
    optimizer = torch.optim.Adam([weights], lr=LEARNING_RATE, foreach=False)
    pair_rewards = rewards.ndim == 3
    if pair_rewards:
        # A diagonal mask excludes the first draw from the second.
        diagonal = torch.eye(available.shape[1], dtype=torch.bool, device=device)
        second_available = available[:, None, :] & ~diagonal
    for _ in range(STEPS):
        optimizer.zero_grad(set_to_none=True)
        logits = torch.einsum("saf,rf->rsa", features, weights) / TEMPERATURE
        first = logits.masked_fill(~available, -torch.inf).softmax(dim=-1)
        if pair_rewards:
            second = logits[:, :, None, :].masked_fill(~second_available, -torch.inf).softmax(dim=-1)
            expected = (second * rewards).sum(dim=-1)
        else:
            expected = rewards
        reward = (first * expected).sum(dim=-1)
        loss = -(mass * reward).sum() + PENALTY * (weights - anchor).square().sum()
        loss.backward()
        optimizer.step()
    result = weights.detach().cpu().numpy()
    if not np.isfinite(result).all():
        raise ValueError(f"Non-finite {device} coefficients")
    return np.rint(result * phase.WEIGHT_SCALE).astype(int).tolist()


def fit(batch, initial, benchmark_cuda, *, trainer=fit_on_device):
    import torch

    torch.set_num_threads(2)
    devices = ["cpu"]
    if benchmark_cuda and torch.cuda.is_available():
        devices.append("cuda")
    weights, timings = {}, {}
    for device in devices:
        weights[device] = trainer(batch, initial, torch, device)
        trials = []
        if benchmark_cuda:
            for _ in range(3):
                start = perf_counter()
                repeat = trainer(batch, initial, torch, device)
                trials.append((perf_counter() - start) * 1000)
                if repeat != weights[device]:
                    raise ValueError(f"Non-repeatable integer coefficients on {device}")
            timings[device] = median(trials)
    parity = weights.get("cuda") == weights["cpu"] if "cuda" in weights else None
    device = "cuda" if parity and timings["cuda"] < timings["cpu"] else "cpu"
    return weights[device], dict(device=device, warmed_median_ms=timings, coefficient_parity=parity)


def evaluate(states, traces, extended, folds, gated, learned, fixed_first):
    learned_name = "fixed-first-learned" if fixed_first else "expected-pair-two"
    results = {name: {} for name in (*BASELINE_NAMES, learned_name)}
    for (fold, mask), ordinary, fitted in zip(folds.items(), gated, learned, strict=True):
        if fold == "full":
            continue
        split, label = fold.split("/", 1)
        for state, used_for_fit in zip(states, mask, strict=True):
            if used_for_fit:
                continue
            key = cascade.state_key(state)
            options = state.options
            menu_oracle = max([0, *(values[1] for values in options.values())])
            fixed = cascade.fixed_rank(options)
            fitted_orders = cascade.ml_rank(options, fitted)
            if fixed_first:
                fitted_orders = shortlist.mixed_shortlist(fixed, fitted_orders)
            rankings = fixed, cascade.ml_rank(options, ordinary), fitted_orders
            for name, orders in zip(results, rankings, strict=True):
                action = select_action(orders, traces[key], extended.get(key))
                gain = 0 if action is None else options[action][1]
                results[name].setdefault(split, []).append(dict(
                    held_out=label, family=state.family, seed=state.seed, deployment=state.deployment,
                    opponent=state.opponent, side=state.side, baseline=state.baseline, gain=gain,
                    action=action, shortlist=orders, menu_oracle=menu_oracle,
                    pair_oracle=max([0, *(options[item][1] for item in orders)])))
    return results


def summarize_rows(rows):
    report = phase.summarize(rows)
    report["missed_in_shortlist"] = mean(row["menu_oracle"] - row["pair_oracle"] for row in rows)
    report["missed_in_forecast"] = mean(row["pair_oracle"] - row["gain"] for row in rows)
    return report


def summarize_by(rows, field):
    return {label: summarize_rows([row for row in rows if row[field] == label])
            for label in sorted({row[field] for row in rows})}


def summarize(results):
    return {name: {split: {**summarize_rows(rows), "by_fold": summarize_by(rows, "held_out"),
                           "by_family": summarize_by(rows, "family")}
                   for split, rows in groups.items()} for name, groups in results.items()}


def read_states(indices, selective):
    original, traces = trajectory.load_states(indices)
    states, _ = trajectory.expand_states(original, traces)
    extended = load_extended_traces(indices, traces) if selective else {}
    return states, traces, extended


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--holdout", type=Path, action="append", default=[])
    parser.add_argument("--selective", action="store_true", help="use 320-tick selection where traces are present")
    parser.add_argument("--fixed-first", action="store_true", help="learn only the companion to the first fixed order")
    parser.add_argument("--benchmark-cuda", action="store_true")
    parser.add_argument("indices", type=Path, nargs="+")
    args = parser.parse_args()
    states, traces, extended = read_states(args.indices, args.selective)
    folds = trajectory.fitting_folds(states)
    gated_states = shortlist.gated_states(states, traces)
    gate_batch = next(interactions.regularized_batches(pairwise.build_batches(gated_states, folds)))
    (gated,), _ = shortlist.fit([gate_batch], False)
    batch = build_batch(states, traces, extended, folds, args.fixed_first)
    learned, timing = fit(batch, gated, args.benchmark_cuda)
    results = evaluate(states, traces, extended, folds, gated, learned, args.fixed_first)
    for holdout in args.holdout:
        held, held_traces, held_extended = read_states([holdout], args.selective)
        if {state.seed for state in held} & {state.seed for state in states}:
            raise ValueError("Training and holdout map seeds overlap")
        split = "-".join(sorted({state.cohort for state in held}))
        name = f"diagnostic-{split}"
        if name in results[BASELINE_NAMES[0]]:
            raise ValueError(f"Repeated diagnostic group {split}")
        masks = {f"{name}/holdout": np.zeros(len(held), dtype=bool)}
        held_results = evaluate(held, held_traces, held_extended, masks, gated[:1], learned[:1], args.fixed_first)
        for name, groups in held_results.items():
            results[name].update(groups)
    args.out.mkdir(parents=True, exist_ok=True)
    hashes = {}
    for name, bank in zip(tuple(results)[1:], (gated, learned), strict=True):
        coefficients = bank[0]
        if len(coefficients) != interactions.WIDTH or not any(coefficients) or max(map(abs, coefficients)) > 1_000_000:
            raise ValueError(f"{name} cannot be used with the native ranker")
        path = args.out / f"{name}.txt"
        path.write_text(",".join(map(str, coefficients)), encoding="ascii")
        hashes[name] = hashlib.sha256(path.read_bytes()).hexdigest()
    report = dict(states=len(states), multi_order_states=len(batch[0]), selective_states=len(extended),
                  fixed_first=args.fixed_first, timing=timing,
                  weights_sha256=hashes, models=summarize(results), predictions=results,
                  index_sha256={str(path): hashlib.sha256(path.read_bytes()).hexdigest()
                                for path in [*args.indices, *args.holdout]})
    (args.out / "fit-index.json").write_text(json.dumps(report, indent=2), encoding="utf-8")
    print(json.dumps({key: report[key] for key in ("states", "multi_order_states", "selective_states", "timing")}))
    print(json.dumps({name: {split: entry["points"] for split, entry in groups.items()}
                      for name, groups in report["models"].items()}), flush=True)


if __name__ == "__main__":
    main()
